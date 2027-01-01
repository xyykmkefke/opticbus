#!/usr/bin/env python3
"""Offline evaluation of the OpticBus gaze calibration model.

Recomputes the host's calibration features from dumped landmarks (the files written by
`optic-gaze-calibrate` with OPTIC_CALIB_LANDMARKS / OPTIC_CALIB_LOG), mirroring the Rust
math in crates/optic-core/src/{geometry,vision}.rs:

  * iris-offset gaze angles (`backproject_eyes` + `gaze_angles`)
  * 6-DoF PnP head pose over the 16 canonical landmarks (`solve_head_pose` / `head_euler_deg`,
    with the 2D fallback)
  * blendshape calibration features via models/face_blendshapes.onnx (`blendshape_calib_features`)
  * world gaze = raw + k * radians(head)  (k = HEAD_GAZE_GAIN = 0.5)
  * 8-feature (OGCL v6), 11-feature (OGCL v7 quadratic) or 11-active-feature (OGCL v8
    vertical-eyelid interactions) column-normalised ridge fit, feature clamping, output clamp to
    [0, 1]; v7/v8 mirror the host: the 7 base features are clamped and derived terms are
    recomputed from the clamped base columns

and reports:

  1. data summary (+ an optional cross-check against the host trace's SAMPLE raw/head values)
  2. leave-one-target-out CV on the calibration dump: sample error, per-target mean error,
     worst target (all in percent of screen) and 3x3 region hits (mean prediction in the
     same screen cell as the target)
  3. cross-run error: fit on the calibration dump, predict the verify dump (+ region hits)
  4. optional candidates: other feature sets, k sweep, lambda sweep, per-axis feature sets

Usage:
  python scripts/eval_gaze.py --calib calib_lm11.txt calib_trace11.log
  python scripts/eval_gaze.py --calib calib_lm11.txt --verify verify_lm6.txt
  python scripts/eval_gaze.py --calib calib_lm11.txt --verify verify_lm6.txt --features v7  (host OGCL v7 mirror)
  python scripts/eval_gaze.py --calib calib_lm11.txt --verify verify_lm6.txt --features v8  (host OGCL v8 mirror)
  python scripts/eval_gaze.py --calib calib_lm9.txt --verify verify_lm4.txt --candidates
  python scripts/eval_gaze.py --matrix-calib calib_lm7.txt calib_lm8.txt calib_lm9.txt calib_lm11.txt \
                              --matrix-verify verify_lm4.txt verify_lm6.txt   (cross-session matrix)
  python scripts/eval_gaze.py --matrix-calib ... --matrix-verify ... --adopt-check  (+ adoption rule table)
  python scripts/eval_gaze.py --selftest        (numpy only: region mapping, ridge fit/predict, region hits)

Requires numpy and onnxruntime (only for the blendshape model).
"""
import argparse
import math
import os
import re
import sys

import numpy as np

# ---- constants mirrored from geometry.rs / vision.rs ----
CAM_W, CAM_H, CAM_HFOV = 1280, 720, 78.0
FX = (CAM_W * 0.5) / math.tan(math.radians(CAM_HFOV * 0.5))
FY = FX
CX, CY = CAM_W * 0.5, CAM_H * 0.5
IPD_MM = 63.0
EYE_RADIUS_MM = 12.0
MIN_IRIS_SPACING_PX = 4.0
NEUTRAL_NOSE_RATIO = 0.36
POSE_LANDMARKS = [33, 133, 362, 263, 1, 168, 152, 61, 291, 10, 234, 454, 6, 197, 195, 5]
POSE_MODEL_MM = np.array(
    [
        [-44.46, -26.64, -31.73],
        [-18.56, -25.85, -37.58],
        [18.56, -25.85, -37.58],
        [44.46, -26.64, -31.73],
        [0.00, 11.27, -74.76],
        [0.00, -32.71, -52.36],
        [0.00, 94.03, -42.64],
        [-24.56, 43.43, -42.84],
        [24.56, 43.43, -42.84],
        [0.00, -82.62, -44.82],
        [-76.64, -6.73, 24.36],
        [76.64, -6.73, 24.36],
        [0.00, -24.73, -57.89],
        [0.00, -17.28, -63.17],
        [0.00, -10.59, -67.75],
        [0.00, -3.66, -72.43],
    ],
    dtype=np.float64,
)
POSE_MAX_RMS_PX = 12.0
HEAD_GAZE_GAIN = 0.5
CALIB_RIDGE_LAMBDA = 1e-3
CALIB_FEATURES = 14
BS_INPUT_NAME = "serving_default_input_points:0"
# blendshape indices used by blendshape_gaze / blendshape_calib_features
BS_LOOK_IN_LEFT, BS_LOOK_IN_RIGHT, BS_LOOK_OUT_LEFT, BS_LOOK_OUT_RIGHT = 13, 14, 15, 16
BS_LOOK_UP_LEFT, BS_LOOK_UP_RIGHT, BS_LOOK_DOWN_LEFT, BS_LOOK_DOWN_RIGHT = 17, 18, 11, 12
BS_BLINK_LEFT, BS_BLINK_RIGHT = 9, 10
BS_SQUINT_LEFT, BS_SQUINT_RIGHT = 19, 20
BS_BROW_INNER_UP, BS_BROW_OUTER_UP_LEFT, BS_BROW_OUTER_UP_RIGHT = 3, 4, 5


# ---- landmark dump + trace parsing ----


def load_landmarks(path):
    rows = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            p = line.split()
            if not p or p[0] != "L":
                continue
            idx = int(p[1])
            u = float(p[2])
            v = float(p[3])
            lm = np.array([float(x) for x in p[4:]], dtype=np.float64).reshape(478, 3)
            rows.append({"idx": idx, "target": (u, v), "lm": lm})
    return rows


def load_trace_samples(path):
    """`SAMPLE index=K target=(u,v) raw=(x,y) head=(yaw,pitch,roll) conf=..` -> dict."""
    out = {}
    if not path:
        return out
    pat = re.compile(
        r"^SAMPLE index=(\d+) .*raw=\(([-+0-9.eE]+),([-+0-9.eE]+)\) "
        r"head=\(([-+0-9.eE]+),([-+0-9.eE]+),([-+0-9.eE]+)\)"
    )
    with open(path, encoding="utf-8") as f:
        for line in f:
            m = pat.match(line.strip())
            if m:
                idx = int(m.group(1))
                out[idx] = {
                    "raw": np.array([float(m.group(2)), float(m.group(3))]),
                    "head": np.array([float(m.group(4)), float(m.group(5)), float(m.group(6))]),
                }
    return out


# ---- Rust geometry port ----


def rodrigues(r):
    th = float(np.linalg.norm(r))
    if th < 1e-9:
        return np.eye(3)
    s, c = math.sin(th), math.cos(th)
    k = np.asarray(r, dtype=np.float64) / th
    K = np.array([[0.0, -k[2], k[1]], [k[2], 0.0, -k[0]], [-k[1], k[0], 0.0]])
    return np.eye(3) + s * K + (1.0 - c) * (K @ K)


def project_pose(m, t, p):
    q = m @ p
    z = max(q[2] + t[2], 1e-3)
    return np.array([FX * (q[0] + t[0]) / z + CX, FY * (q[1] + t[1]) / z + CY])


def solve_head_pose(lm, z0_mm):
    obs = lm[POSE_LANDMARKS, :2]

    def residuals(r, t):
        m = rodrigues(r)
        out = np.zeros(32)
        for k in range(16):
            q = project_pose(m, t, POSE_MODEL_MM[k])
            out[2 * k] = q[0] - obs[k, 0]
            out[2 * k + 1] = q[1] - obs[k, 1]
        return out

    r = np.zeros(3)
    t = np.array([0.0, 0.0, min(max(z0_mm, 150.0), 2000.0)])
    lam = 1e-2
    res = residuals(r, t)
    cost = float(res @ res)
    if not math.isfinite(cost):
        return None
    for _ in range(40):
        eps = 1e-3
        j = np.zeros((32, 6))
        for k in range(6):
            r2, t2 = r.copy(), t.copy()
            if k < 3:
                r2[k] += eps
            else:
                t2[k - 3] += eps
            j[:, k] = (residuals(r2, t2) - res) / eps
        h = j.T @ j
        g = j.T @ res
        accepted = False
        for _ in range(12):
            a = h.copy()
            for d in range(6):
                a[d, d] += lam * max(h[d, d], 1e-6)
            try:
                step = np.linalg.solve(a, -g)
            except np.linalg.LinAlgError:
                lam *= 10.0
                continue
            r_try = r + step[:3]
            t_try = t + step[3:]
            if t_try[2] < 50.0:
                lam *= 10.0
                continue
            res_try = residuals(r_try, t_try)
            cost_try = float(res_try @ res_try)
            if math.isfinite(cost_try) and cost_try < cost:
                r, t, res, cost = r_try, t_try, res_try, cost_try
                lam = max(lam * 0.3, 1e-9)
                accepted = True
                break
            lam *= 10.0
        if not accepted:
            break
        if math.sqrt(cost / 16.0) < 0.05:
            break
    rms = math.sqrt(cost / 16.0)
    if not math.isfinite(rms) or rms > POSE_MAX_RMS_PX:
        return None

    m = rodrigues(r)
    fwd = -m[:, 2]
    yaw = math.degrees(math.atan2(-fwd[0], -fwd[2]))
    pitch = math.degrees(math.asin(max(-1.0, min(1.0, -fwd[1]))))
    le = (POSE_MODEL_MM[2] + POSE_MODEL_MM[3]) * 0.5
    re_ = (POSE_MODEL_MM[0] + POSE_MODEL_MM[1]) * 0.5
    e = m @ (le - re_)
    roll = math.degrees(math.atan2(-e[1], e[0]))
    return np.array([yaw, pitch, roll]), t


def eye_centre(lm, a, b):
    return (lm[a, :2] + lm[b, :2]) * 0.5


def head_euler_deg(lm):
    d = lm[473, :2] - lm[468, :2]
    ipd_px = float(np.linalg.norm(d))
    z0 = FX * IPD_MM / ipd_px if ipd_px > 1.0 and math.isfinite(ipd_px) else 450.0
    pose = solve_head_pose(lm, z0)
    if pose is not None:
        return pose[0], z0
    # 2D fallback (head_euler_deg_2d)
    right_eye = eye_centre(lm, 33, 133)
    left_eye = eye_centre(lm, 362, 263)
    eye_mid = (right_eye + left_eye) * 0.5
    eye_dx, eye_dy = left_eye[0] - right_eye[0], left_eye[1] - right_eye[1]
    eye_dist = max(math.hypot(eye_dx, eye_dy), 1e-3)
    roll = math.atan2(eye_dy, eye_dx)
    nose = lm[1, :2]
    yaw = math.atan((eye_mid[0] - nose[0]) / (0.5 * eye_dist))
    chin = lm[152, :2]
    eye_to_chin = max(abs(chin[1] - eye_mid[1]), 1e-3)
    ratio = (nose[1] - eye_mid[1]) / eye_to_chin
    pitch = math.atan((NEUTRAL_NOSE_RATIO - ratio) * 1.6)
    return np.degrees(np.array([yaw, pitch, roll])), z0


def gaze_angles_rad(lm, eye_z_mm):
    """Rust gaze_angles(): radians, +x = subject's right, +y = up."""
    if not math.isfinite(eye_z_mm) or eye_z_mm <= 1.0:
        return None
    right_eye = eye_centre(lm, 33, 133)
    left_eye = eye_centre(lm, 362, 263)
    r_iris, l_iris = lm[468, :2], lm[473, :2]
    if not np.all(np.isfinite([r_iris[0], r_iris[1], l_iris[0], l_iris[1]])):
        return None
    gx_px = -((r_iris[0] - right_eye[0]) + (l_iris[0] - left_eye[0])) * 0.5
    gy_px = -((r_iris[1] - right_eye[1]) + (l_iris[1] - left_eye[1])) * 0.5
    scale = eye_z_mm / (EYE_RADIUS_MM * FX)
    sx = min(max(gx_px * scale, -1.0), 1.0)
    sy = min(max(gy_px * scale, -1.0), 1.0)
    return np.array([math.asin(sx), math.asin(sy)])


def backproject_eye_z(lm):
    a, b = lm[468, :2], lm[473, :2]
    du = abs(a[0] - b[0])
    if du < MIN_IRIS_SPACING_PX:
        return None
    return FX * IPD_MM / du


# ---- blendshape features ----


def blendshape_subset():
    here = os.path.dirname(os.path.abspath(__file__))
    src_path = os.path.join(here, "..", "crates", "optic-core", "src", "vision.rs")
    with open(src_path, encoding="utf-8") as f:
        src = f.read()
    m = re.search(r"pub const BLENDSHAPE_SUBSET: \[usize; 146\] = \[(.*?)\];", src, re.S)
    if not m:
        raise SystemExit("could not parse BLENDSHAPE_SUBSET from vision.rs")
    return [int(x) for x in re.findall(r"\d+", m.group(1))]


def blendshape_features(rows, model_path):
    try:
        import onnxruntime as ort
    except ImportError:
        raise SystemExit("onnxruntime is required for blendshape features (pip install onnxruntime)")
    sub = blendshape_subset()
    sess = ort.InferenceSession(model_path, providers=["CPUExecutionProvider"])
    n = len(rows)
    # The exported model is fixed to batch 1.
    inp = np.zeros((1, 146, 2), dtype=np.float32)
    out = np.zeros((n, 52))
    for r, row in enumerate(rows):
        lm = row["lm"]
        for i, li in enumerate(sub):
            inp[0, i, 0] = lm[li, 0]
            inp[0, i, 1] = lm[li, 1]
        out[r] = sess.run(None, {BS_INPUT_NAME: inp})[0].reshape(52)
    look_x = (out[:, BS_LOOK_IN_LEFT] + out[:, BS_LOOK_OUT_RIGHT]) - (
        out[:, BS_LOOK_IN_RIGHT] + out[:, BS_LOOK_OUT_LEFT]
    )
    look_y = (out[:, BS_LOOK_UP_LEFT] + out[:, BS_LOOK_UP_RIGHT]) - (
        out[:, BS_LOOK_DOWN_LEFT] + out[:, BS_LOOK_DOWN_RIGHT]
    )
    blink = 0.5 * (out[:, BS_BLINK_LEFT] + out[:, BS_BLINK_RIGHT])
    squint = 0.5 * (out[:, BS_SQUINT_LEFT] + out[:, BS_SQUINT_RIGHT])
    brow = (out[:, BS_BROW_INNER_UP] + out[:, BS_BROW_OUTER_UP_LEFT] + out[:, BS_BROW_OUTER_UP_RIGHT]) / 3.0
    return np.column_stack([look_x, look_y, blink, squint, brow])


# ---- dataset ----


class Run:
    def __init__(self, label, rows, blend, k):
        self.label = label
        self.rows = rows
        self.T = np.array([r["idx"] // 6 for r in rows], dtype=int)
        self.U = np.array([r["target"][0] for r in rows], dtype=np.float64)
        self.V = np.array([r["target"][1] for r in rows], dtype=np.float64)
        self.raw = np.zeros((len(rows), 2))
        self.head = np.zeros((len(rows), 3))
        self.head_fallback = 0
        for i, r in enumerate(rows):
            lm = r["lm"]
            h, _ = head_euler_deg(lm)
            self.head[i] = h
            if abs(h[0]) > 89.0 or not np.all(np.isfinite(h)):
                self.head_fallback += 1
            g = gaze_angles_rad(lm, backproject_eye_z(lm))
            if g is None:
                g = np.array([0.0, 0.0])
            self.raw[i] = g
        self.blend = blend
        self.k = k
        self.world = self.raw + k * np.radians(self.head[:, :2])

    def n_targets(self):
        return int(self.T.max()) + 1


def columns(run, names):
    cols = {
        "wx": run.world[:, 0],
        "wy": run.world[:, 1],
        "gx": run.raw[:, 0],
        "gy": run.raw[:, 1],
        "look_x": run.blend[:, 0],
        "look_y": run.blend[:, 1],
        "blink": run.blend[:, 2],
        "squint": run.blend[:, 3],
        "brow": run.blend[:, 4],
        "wy*bl": run.world[:, 1] * run.blend[:, 2],
        "wy*sq": run.world[:, 1] * run.blend[:, 3],
        "wy*br": run.world[:, 1] * run.blend[:, 4],
        "wx2": run.world[:, 0] ** 2,
        "wy2": run.world[:, 1] ** 2,
        "wxwy": run.world[:, 0] * run.world[:, 1],
        "look_x2": run.blend[:, 0] ** 2,
        "look_y2": run.blend[:, 1] ** 2,
        "yaw": np.radians(run.head[:, 0]),
        "pitch": np.radians(run.head[:, 1]),
    }
    return np.column_stack([np.ones(len(run.rows))] + [cols[n] for n in names])


def matrix(run, names):
    return columns(run, names)


# ---- ridge fit / predict (mirrors GazeCalibration::fit / predict) ----

V6_NAMES = ["wx", "wy", "look_x", "look_y", "blink", "squint", "brow"]
V7_NAMES = ["wx", "wy", "wx2", "wy2", "wxwy", "look_x", "look_y", "blink", "squint", "brow"]
V8_NAMES = ["wx", "wy", "look_x", "look_y", "blink", "squint", "brow", "wy*bl", "wy*sq", "wy*br"]
# Derived terms are recomputed from the clamped base columns, matching OGCL v7/v8 predict.
DERIVED_FEATURES = {
    "wx2": ("wx", "wx"),
    "wy2": ("wy", "wy"),
    "wxwy": ("wx", "wy"),
    "look_x2": ("look_x", "look_x"),
    "look_y2": ("look_y", "look_y"),
    "wy*bl": ("wy", "blink"),
    "wy*sq": ("wy", "squint"),
    "wy*br": ("wy", "brow"),
}


def _raw_indices(names):
    return [i for i, n in enumerate(names) if n not in DERIVED_FEATURES]


def _derive(z, names):
    for j, n in enumerate(names):
        bases = DERIVED_FEATURES.get(n)
        if bases and all(b in names for b in bases):
            vals = np.ones(z.shape[0])
            for b in bases:
                vals = vals * z[:, 1 + names.index(b)]
            z[:, 1 + j] = vals


def fit(X, Y, lam=CALIB_RIDGE_LAMBDA, names=None):
    xtx = X.T @ X
    xty = X.T @ Y
    scale = np.sqrt(np.diag(xtx))
    scale[scale < 1e-6] = 1.0
    a = xtx / np.outer(scale, scale)
    a[np.diag_indices_from(a)] += lam
    w = np.linalg.solve(a, xty / scale[:, None]) / scale[:, None]
    if names is None:
        lo = X[:, 1:].min(0)
        hi = X[:, 1:].max(0)
    else:
        raw = _raw_indices(names)
        cols = [1 + i for i in raw]
        lo = X[:, cols].min(0) if cols else X[:, 1:].min(0)
        hi = X[:, cols].max(0) if cols else X[:, 1:].max(0)
    return w, lo, hi


def predict(w, lo, hi, X, names=None):
    z = X.copy()
    if names is None:
        z[:, 1:] = np.clip(z[:, 1:], lo, hi)
    else:
        cols = [1 + i for i in _raw_indices(names)]
        if cols:
            z[:, cols] = np.clip(z[:, cols], lo, hi)
        _derive(z, names)
    return np.clip(z @ w, 0.0, 1.0)


def fit_predict_cv(T, U, V, Xu, Xv, lam=CALIB_RIDGE_LAMBDA, names_u=None, names_v=None):
    """Leave-one-target-out CV; Xu for the u output, Xv for the v output."""
    preds = np.zeros((len(T), 2))
    for t in np.unique(T):
        te = T == t
        wu, lou, hiu = fit(Xu[~te], U[~te, None], lam, names_u)
        wv, lov, hiv = fit(Xv[~te], V[~te, None], lam, names_v)
        preds[te, 0] = predict(wu, lou, hiu, Xu[te], names_u)[:, 0]
        preds[te, 1] = predict(wv, lov, hiv, Xv[te], names_v)[:, 0]
    se = np.hypot(preds[:, 0] - U, preds[:, 1] - V)
    tmean = []
    for t in np.unique(T):
        m = T == t
        want = (U[m][0], V[m][0])
        tmean.append(math.hypot(preds[m, 0].mean() - want[0], preds[m, 1].mean() - want[1]))
    return se.mean(), float(np.mean(tmean)), float(np.max(tmean)), preds


def cross_run(cal, ver, names_u, names_v=None, lam=CALIB_RIDGE_LAMBDA, k=None):
    names_v = names_u if names_v is None else names_v
    ck, vk = _with_k(cal, k), _with_k(ver, k)
    Xu_c, Xv_c = matrix(ck, names_u), matrix(ck, names_v)
    Xu_v, Xv_v = matrix(vk, names_u), matrix(vk, names_v)
    wu, lou, hiu = fit(Xu_c, ck.U[:, None], lam, names_u)
    wv, lov, hiv = fit(Xv_c, ck.V[:, None], lam, names_v)
    pu = predict(wu, lou, hiu, Xu_v, names_u)[:, 0]
    pv = predict(wv, lov, hiv, Xv_v, names_v)[:, 0]
    return pu, pv


def _with_k(run, k):
    if k is None or k == run.k:
        return run
    clone = Run.__new__(Run)
    clone.__dict__.update(run.__dict__)
    clone.k = k
    clone.world = run.raw + k * np.radians(run.head[:, :2])
    return clone


def cross_errors(cal, ver, names_u, names_v=None, lam=CALIB_RIDGE_LAMBDA, k=None):
    vk = _with_k(ver, k)
    pu, pv = cross_run(cal, ver, names_u, names_v, lam, k)
    T, U, V = vk.T, vk.U, vk.V
    se = np.hypot(pu - U, pv - V)
    per_target = []
    for t in np.unique(T):
        m = T == t
        want = (U[m][0], V[m][0])
        per_target.append((int(t), want, (pu[m].mean(), pv[m].mean()),
                           math.hypot(pu[m].mean() - want[0], pv[m].mean() - want[1])))
    return se.mean(), per_target


def pct(x):
    return f"{x * 100:5.1f}%"


def region_of(u, v):
    """Row-major 3x3 screen region index (0..8), matching optic-gaze-calibrate::region_of."""
    def cell(x):
        if not math.isfinite(x):
            return 0
        return int(min(max(math.floor(x * 3.0), 0), 2))
    return cell(v) * 3 + cell(u)


def target_region_hits(T, U, V, pu, pv):
    """Targets whose mean prediction lands in the same 3x3 cell as the target."""
    hits = 0
    total = 0
    for t in np.unique(T):
        m = T == t
        total += 1
        want = (float(U[m][0]), float(V[m][0]))
        got = (float(np.mean(pu[m])), float(np.mean(pv[m])))
        if region_of(*got) == region_of(*want):
            hits += 1
    return hits, total


def per_target_hits(per):
    return sum(1 for (_, want, got, _) in per if region_of(*got) == region_of(*want)), len(per)


def region_tag(hits, total):
    return f"region hits {hits}/{total}"


# ---- reporting ----


def summarize(run, trace):
    print(f"[{run.label}] {len(run.rows)} samples, {run.n_targets()} targets")
    yaw = run.head[:, 0]
    pitch = run.head[:, 1]
    print(
        f"  head yaw {yaw.min():+.2f}..{yaw.max():+.2f} deg (mean {yaw.mean():+.2f}), "
        f"pitch {pitch.min():+.2f}..{pitch.max():+.2f} deg (mean {pitch.mean():+.2f})"
    )
    print(
        f"  raw gaze x {np.degrees(run.raw[:, 0]).min():+.2f}..{np.degrees(run.raw[:, 0]).max():+.2f} deg, "
        f"y {np.degrees(run.raw[:, 1]).min():+.2f}..{np.degrees(run.raw[:, 1]).max():+.2f} deg"
    )
    if trace:
        d_raw, d_head = [], []
        for i, r in enumerate(run.rows):
            t = trace.get(r["idx"])
            if t is None:
                continue
            d_raw.append(np.abs(np.degrees(run.raw[i] - t["raw"])).max())
            d_head.append(np.abs(run.head[i] - t["head"]).max())
        if d_raw:
            print(
                f"  trace cross-check ({len(d_raw)} SAMPLE lines): max |raw| diff "
                f"{max(d_raw):.3f} deg, max |head| diff {max(d_head):.3f} deg"
            )
        else:
            print("  trace cross-check: no SAMPLE lines matched")


CANDIDATES = [
    ("base8 (current)", ["wx", "wy", "look_x", "look_y", "blink", "squint", "brow"], None),
    ("base8 + wx2,wy2", ["wx", "wy", "wx2", "wy2", "look_x", "look_y", "blink", "squint", "brow"], None),
    (
        "base8 + wx2,wy2,wxwy (OGCL v7)",
        V7_NAMES,
        None,
    ),
    (
        "base8 + wy*bl,wy*sq,wy*br (OGCL v8)",
        V8_NAMES,
        None,
    ),
    ("gaze only (wx,wy)", ["wx", "wy"], None),
    ("gaze+look (4)", ["wx", "wy", "look_x", "look_y"], None),
    ("gaze+lids (5)", ["wx", "wy", "blink", "squint", "brow"], None),
    ("base8 + yaw,pitch", ["wx", "wy", "look_x", "look_y", "blink", "squint", "brow", "yaw", "pitch"], None),
    (
        "per-axis: u=wx,look_x | v=wy,look_y,squint,brow",
        ["wx", "look_x"],
        ["wy", "look_y", "squint", "brow"],
    ),
    (
        "per-axis: u=wx,look_x,blink | v=wy,look_y,blink",
        ["wx", "look_x", "blink"],
        ["wy", "look_y", "blink"],
    ),
    ("nohead (gx,gy,...) k=0", ["gx", "gy", "look_x", "look_y", "blink", "squint", "brow"], None),
]


def report_candidates(cal, ver, lam):
    print("\n-- candidate feature sets (LOTO on calib | cross-run fit calib -> verify) --")
    for label, names_u, names_v in CANDIDATES:
        cu = _with_k(cal, 0.0) if label.startswith("nohead") else cal
        k = 0.0 if label.startswith("nohead") else None
        names_v = names_v or names_u
        Xu, Xv = matrix(cu, names_u), matrix(cu, names_v)
        se, tm, tmax, preds = fit_predict_cv(cu.T, cu.U, cu.V, Xu, Xv, lam, names_u, names_v)
        hits, total = target_region_hits(cu.T, cu.U, cu.V, preds[:, 0], preds[:, 1])
        line = (
            f"  {label:46s} LOTO sample {pct(se)} target-mean {pct(tm)} worst {pct(tmax)} "
            f"{region_tag(hits, total)}"
        )
        if ver is not None:
            cse, per = cross_errors(cal, ver, names_u, names_v, lam, k)
            worst = max(e for (_, _, _, e) in per)
            ch, ct = per_target_hits(per)
            line += (
                f"  |  cross sample {pct(cse)} target-mean {pct(np.mean([e for (_, _, _, e) in per]))} "
                f"worst {pct(worst)} {region_tag(ch, ct)}"
            )
        print(line)


def report_k_sweep(cal, ver, lam):
    print("\n-- head-gain k sweep (base8) --")
    names = ["wx", "wy", "look_x", "look_y", "blink", "squint", "brow"]
    for k in [0.0, 0.25, 0.5, 0.75, 1.0]:
        ck = _with_k(cal, k)
        X = matrix(ck, names)
        se, tm, tmax, preds = fit_predict_cv(ck.T, ck.U, ck.V, X, X, lam, names, names)
        hits, total = target_region_hits(ck.T, ck.U, ck.V, preds[:, 0], preds[:, 1])
        line = (
            f"  k={k:4.2f}  LOTO sample {pct(se)} target-mean {pct(tm)} worst {pct(tmax)} "
            f"{region_tag(hits, total)}"
        )
        if ver is not None:
            cse, per = cross_errors(cal, ver, names, None, lam, k)
            worst = max(e for (_, _, _, e) in per)
            ch, ct = per_target_hits(per)
            line += (
                f"  |  cross sample {pct(cse)} target-mean {pct(np.mean([e for (_, _, _, e) in per]))} "
                f"worst {pct(worst)} {region_tag(ch, ct)}"
            )
        print(line)


def report_lambda_sweep(cal, ver, k):
    print("\n-- ridge lambda sweep (base8) --")
    names = ["wx", "wy", "look_x", "look_y", "blink", "squint", "brow"]
    ck = _with_k(cal, k)
    X = matrix(ck, names)
    for lam in [1e-6, 1e-5, 1e-4, 1e-3, 1e-2, 1e-1, 1.0]:
        se, tm, tmax, preds = fit_predict_cv(ck.T, ck.U, ck.V, X, X, lam, names, names)
        hits, total = target_region_hits(ck.T, ck.U, ck.V, preds[:, 0], preds[:, 1])
        line = (
            f"  lambda={lam:7.0e}  LOTO sample {pct(se)} target-mean {pct(tm)} worst {pct(tmax)} "
            f"{region_tag(hits, total)}"
        )
        if ver is not None:
            cse, per = cross_errors(cal, ver, names, None, lam, None)
            worst = max(e for (_, _, _, e) in per)
            ch, ct = per_target_hits(per)
            line += (
                f"  |  cross sample {pct(cse)} target-mean {pct(np.mean([e for (_, _, _, e) in per]))} "
                f"worst {pct(worst)} {region_tag(ch, ct)}"
            )
        print(line)


def load_runs(paths, model_path, k):
    runs = []
    for path in paths:
        rows = load_landmarks(path)
        if not rows:
            raise SystemExit(f"no landmark rows in {path}")
        runs.append(Run(os.path.basename(path), rows, blendshape_features(rows, model_path), k))
    return runs


def report_matrix_runs(cal_runs, ver_runs, k, lam):
    """Cross-session matrix: fit each calibration run, predict each verify run."""
    names = ["wx", "wy", "look_x", "look_y", "blink", "squint", "brow"]
    print(f"\n-- cross-session matrix (k={k}, lambda={lam:g}; cell = target-mean / worst target, region hits) --")
    print("  fit \\ verify      " + "".join(f"{v.label:>30s}" for v in ver_runs))
    cells = []
    for c in cal_runs:
        line = f"  {c.label:<18s}"
        for v in ver_runs:
            _se, per = cross_errors(c, v, names, None, lam, None)
            tm = float(np.mean([e for (_, _, _, e) in per]))
            worst = max(e for (_, _, _, e) in per)
            hits, total = per_target_hits(per)
            cell = f"{pct(tm).strip()} / {pct(worst).strip()} {hits}/{total}"
            line += f"{cell:>30s}"
            cells.append((c.label, v.label, tm, worst, hits, total))
        print(line)
    full = sum(1 for c in cells if c[4] == c[5])
    good = sum(1 for c in cells if c[4] * 9 >= c[5] * 8)
    worst_cell = max(cells, key=lambda c: c[3])
    print(
        f"  pairs {len(cells)}: all-9 region hits {full}, >= 8/9 hits {good}; worst pair "
        f"{worst_cell[0]} -> {worst_cell[1]} ({pct(worst_cell[2])} mean / {pct(worst_cell[3])} worst, "
        f"{worst_cell[4]}/{worst_cell[5]} regions)"
    )


def adopt_check(cal_runs, ver_runs, lam):
    """Apply the AGENT_GUARDRAILS model-adoption rule to every candidate feature set.

    A candidate is adopted only if its LOTO target-mean error is better than base8 on at least two
    calibration runs and its cross-session target-mean error is never worse on any calib x verify
    pair. Region hits are printed next to the errors.
    """
    def loto(run, names_u, names_v, k):
        cu = _with_k(run, k) if k is not None else run
        names_v = names_v or names_u
        Xu, Xv = matrix(cu, names_u), matrix(cu, names_v)
        _se, tm, _tmax, preds = fit_predict_cv(cu.T, cu.U, cu.V, Xu, Xv, lam, names_u, names_v)
        hits, total = target_region_hits(cu.T, cu.U, cu.V, preds[:, 0], preds[:, 1])
        return tm, hits, total

    def cross(cal, ver, names_u, names_v, k):
        _se, per = cross_errors(cal, ver, names_u, names_v, lam, k)
        tm = float(np.mean([e for (_, _, _, e) in per]))
        worst = max(e for (_, _, _, e) in per)
        hits, total = per_target_hits(per)
        return tm, worst, hits, total

    base_label, base_u, base_v = CANDIDATES[0]
    base_loto = [loto(r, base_u, base_v, None)[0] for r in cal_runs]
    base_cross = [cross(c, v, base_u, base_v, None)[0] for c in cal_runs for v in ver_runs]
    print(f"\n-- adoption rule check (baseline {base_label}; better on >= 2 calib runs, never worse on any cross-session pair) --")
    for label, names_u, names_v in CANDIDATES:
        k = 0.0 if label.startswith("nohead") else None
        loto_res = [loto(r, names_u, names_v, k) for r in cal_runs]
        cross_res = [cross(c, v, names_u, names_v, k) for c in cal_runs for v in ver_runs]
        better = sum(1 for a, b in zip(loto_res, base_loto) if a[0] < b - 1e-9)
        worse = sum(1 for a, b in zip(cross_res, base_cross) if a[0] > b + 1e-9)
        worst_delta = max(a[0] - b for a, b in zip(cross_res, base_cross))
        adopted = better >= 2 and worse == 0
        verdict = "baseline" if label == base_label else ("ADOPT" if adopted else "reject")
        loto_hits = sum(x[1] for x in loto_res)
        loto_total = sum(x[2] for x in loto_res)
        cross_hits = sum(x[2] for x in cross_res)
        cross_total = sum(x[3] for x in cross_res)
        print(
            f"  {label:46s} better on {better}/{len(cal_runs)} runs | cross worse on {worse}/{len(cross_res)} pairs "
            f"(worst delta {worst_delta * 100:+5.1f}%) | region LOTO {loto_hits}/{loto_total} cross {cross_hits}/{cross_total} "
            f"| {verdict}"
        )
    print("  (deltas are target-mean error vs the baseline; a candidate needs >= 2 runs better and 0 pairs worse)")


def selftest():
    """Numpy-only checks of the region mapping and the ridge fit/predict (no models, no dumps)."""
    targets = [(0.1 + 0.4 * (i % 3), 0.1 + 0.4 * (i // 3)) for i in range(9)]
    for i, (u, v) in enumerate(targets):
        assert region_of(u, v) == i, (i, region_of(u, v))
    assert region_of(0.0, 0.0) == 0 and region_of(1.0, 1.0) == 8
    assert region_of(-0.5, 2.0) == 6
    assert region_of(float("nan"), 0.5) == 3
    assert region_of(0.5, float("inf")) == 1
    assert region_of(1.0 / 3.0, 0.5) == 4 and region_of(0.333, 0.5) == 3

    rng = np.random.default_rng(7)
    n = 60
    X = np.column_stack([np.ones(n), rng.normal(size=(n, 3))])
    W = np.array([[0.5, 0.4], [0.1, -0.05], [0.08, 0.02], [-0.03, 0.07]])
    Y = X @ W
    w, lo, hi = fit(X, Y, lam=1e-6)
    pred = predict(w, lo, hi, X)
    assert np.allclose(pred, Y, atol=1e-4), float(np.abs(pred - Y).max())
    assert np.all((pred >= 0.0) & (pred <= 1.0))
    far = X[:1].copy()
    far[0, 1:] = [lo[0] - 5.0, hi[1] + 5.0, hi[2] + 1.0]
    clamped = predict(w, lo, hi, far)
    ref = predict(w, lo, hi, np.array([[1.0, lo[0], hi[1], hi[2]]]))
    assert np.allclose(clamped, ref), (clamped, ref)

    # OGCL v7 mirror: quadratic columns are recomputed from clamped wx/wy; only the
    # 7 base columns contribute clamp ranges.
    n7 = 30
    wx = rng.uniform(-0.2, 0.2, n7)
    wy = rng.uniform(-0.2, 0.2, n7)
    Xv7 = np.column_stack([np.ones(n7), wx, wy, wx * wx, wy * wy, wx * wy])
    Yv7 = 0.5 + 1.1 * wx - 0.7 * wy + 0.9 * wx * wx - 0.4 * wy * wy + 0.6 * wx * wy
    w7, lo7, hi7 = fit(Xv7, Yv7[:, None], lam=1e-6, names=V7_NAMES[:5])
    assert lo7.shape == (2,) and hi7.shape == (2,), (lo7, hi7)
    far7 = Xv7[:1].copy()
    far7[0, 1] = lo7[0] - 1.0
    far7[0, 2] = hi7[1] + 1.0
    got7 = predict(w7, lo7, hi7, far7, names=V7_NAMES[:5])
    want7 = np.array([[1.0, lo7[0], hi7[1], lo7[0] ** 2, hi7[1] ** 2, lo7[0] * hi7[1]]]) @ w7
    assert np.allclose(got7, np.clip(want7, 0.0, 1.0)), (got7, want7)

    # OGCL v8 mirror: vertical-eyelid interaction columns are recomputed from the clamped
    # base columns; only the 7 base columns contribute clamp ranges.
    n8 = 30
    wx8 = rng.uniform(-0.2, 0.2, n8)
    wy8 = rng.uniform(-0.2, 0.2, n8)
    lx8 = rng.uniform(-0.3, 0.3, n8)
    ly8 = rng.uniform(-0.3, 0.3, n8)
    bl8 = rng.uniform(0.0, 0.4, n8)
    sq8 = rng.uniform(0.0, 0.4, n8)
    br8 = rng.uniform(0.0, 0.4, n8)
    Xv8 = np.column_stack(
        [
            np.ones(n8),
            wx8,
            wy8,
            lx8,
            ly8,
            bl8,
            sq8,
            br8,
            wy8 * bl8,
            wy8 * sq8,
            wy8 * br8,
        ]
    )
    Yv8 = (
        0.5
        + 1.1 * wx8
        - 0.7 * wy8
        + 0.2 * lx8
        - 0.15 * ly8
        + 0.1 * bl8
        - 0.08 * sq8
        + 0.12 * br8
        + 0.4 * wy8 * bl8
        - 0.3 * wy8 * sq8
        + 0.25 * wy8 * br8
    )
    w8, lo8, hi8 = fit(Xv8, Yv8[:, None], lam=1e-6, names=V8_NAMES)
    assert lo8.shape == (7,) and hi8.shape == (7,), (lo8, hi8)
    far8 = Xv8[:1].copy()
    far8[0, 1] = lo8[0] - 1.0
    far8[0, 2] = hi8[1] + 1.0
    far8[0, 5] = lo8[4] - 1.0
    far8[0, 6] = hi8[5] + 1.0
    far8[0, 7] = hi8[6] + 1.0
    got8 = predict(w8, lo8, hi8, far8, names=V8_NAMES)
    clamped = np.array(
        [
            [
                1.0,
                lo8[0],
                hi8[1],
                Xv8[0, 3],
                Xv8[0, 4],
                lo8[4],
                hi8[5],
                hi8[6],
            ]
        ]
    )
    want8 = np.column_stack(
        [
            clamped,
            clamped[:, 2] * clamped[:, 5],
            clamped[:, 2] * clamped[:, 6],
            clamped[:, 2] * clamped[:, 7],
        ]
    ) @ w8
    assert np.allclose(got8, np.clip(want8, 0.0, 1.0)), (got8, want8)

    T = np.repeat(np.arange(9), 6)
    U = np.array([targets[t][0] for t in T])
    V = np.array([targets[t][1] for t in T])
    pu = U + 0.02
    pv = V - 0.01
    pv[T >= 6] = V[T >= 6] - 0.4
    hits, total = target_region_hits(T, U, V, pu, pv)
    assert (hits, total) == (6, 9), (hits, total)
    per = [
        (t, (U[T == t][0], V[T == t][0]), (float(pu[T == t].mean()), float(pv[T == t].mean())), 0.0)
        for t in range(9)
    ]
    assert per_target_hits(per) == (6, 9)
    perfect = [(t, targets[t], targets[t], 0.0) for t in range(9)]
    assert per_target_hits(perfect) == (9, 9)
    assert region_tag(6, 9) == "region hits 6/9"
    print("eval_gaze selftest ok: region_of 9 targets + edges, ridge fit/predict + clamp, v7/v8 derived-feature clamp, region hits 6/9 and 9/9")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--calib", nargs="+", metavar=("LM", "TRACE"), help="calibration landmark dump + optional trace")
    ap.add_argument("--verify", nargs="+", metavar=("LM", "TRACE"), help="verify landmark dump + optional trace")
    ap.add_argument("--model", default=None, help="face_blendshapes.onnx (default: models/face_blendshapes.onnx)")
    ap.add_argument("--k", type=float, default=HEAD_GAZE_GAIN, help="head gain (default 0.5)")
    ap.add_argument("--lam", type=float, default=CALIB_RIDGE_LAMBDA, help="ridge lambda (default 1e-3)")
    ap.add_argument("--candidates", action="store_true", help="feature-set / k / lambda sweeps")
    ap.add_argument("--matrix-calib", nargs="+", default=None, help="calibration landmark dumps for the cross-session matrix")
    ap.add_argument("--matrix-verify", nargs="+", default=None, help="verify landmark dumps for the cross-session matrix")
    ap.add_argument("--adopt-check", action="store_true", help="apply the model-adoption rule to every candidate on the matrix")
    ap.add_argument(
        "--features",
        choices=["v6", "v7", "v8"],
        default="v6",
        help="feature set for --calib/--verify report (v6 base8 default; v7/v8 mirror host OGCL v7/v8)",
    )
    ap.add_argument("--selftest", action="store_true", help="numpy-only self-test of the region mapping and ridge fit")
    args = ap.parse_args()
    if args.selftest:
        selftest()
        return
    if not args.calib and not args.verify and not (args.matrix_calib and args.matrix_verify):
        ap.error("pass --calib and/or --verify, or --matrix-calib with --matrix-verify")

    here = os.path.dirname(os.path.abspath(__file__))
    model_path = args.model or os.path.join(here, "..", "models", "face_blendshapes.onnx")
    if not os.path.isfile(model_path):
        raise SystemExit(f"blendshape model not found: {model_path} (pass --model)")

    if args.matrix_calib and args.matrix_verify:
        cal_runs = load_runs(args.matrix_calib, model_path, args.k)
        ver_runs = load_runs(args.matrix_verify, model_path, args.k)
        report_matrix_runs(cal_runs, ver_runs, args.k, args.lam)
        if args.adopt_check:
            adopt_check(cal_runs, ver_runs, args.lam)
        return

    def make_run(label, spec, k):
        lm_path = spec[0]
        trace_path = spec[1] if len(spec) > 1 and not spec[1].endswith(".txt") else None
        rows = load_landmarks(lm_path)
        if not rows:
            raise SystemExit(f"no landmark rows in {lm_path}")
        blend = blendshape_features(rows, model_path)
        run = Run(label, rows, blend, k)
        return run, (load_trace_samples(trace_path) if trace_path else None)

    cal = ver = None
    if args.calib:
        cal, trace = make_run("calib", args.calib, args.k)
        summarize(cal, trace)
    if args.verify:
        ver, trace = make_run("verify", args.verify, args.k)
        summarize(ver, trace)

    names = {"v6": V6_NAMES, "v7": V7_NAMES, "v8": V8_NAMES}[args.features]
    if cal is not None:
        X = matrix(cal, names)
        se, tm, tmax, preds = fit_predict_cv(cal.T, cal.U, cal.V, X, X, args.lam, names, names)
        hits, total = target_region_hits(cal.T, cal.U, cal.V, preds[:, 0], preds[:, 1])
        print(
            f"\nLOTO CV (calib, k={args.k}, lambda={args.lam:g}): sample err {pct(se)} "
            f"target-mean {pct(tm)} worst target {pct(tmax)} {region_tag(hits, total)}"
        )
        w, lo, hi = fit(X, np.column_stack([cal.U, cal.V]), args.lam, names)
        print("  weights u:", np.round(w[1:, 0], 3).tolist())
        print("  weights v:", np.round(w[1:, 1], 3).tolist())
        print("  feature clamp lo:", np.round(lo, 3).tolist(), "hi:", np.round(hi, 3).tolist())

    if cal is not None and ver is not None:
        se, per = cross_errors(cal, ver, names, None, args.lam)
        tm = float(np.mean([e for (_, _, _, e) in per]))
        worst = max(e for (_, _, _, e) in per)
        hits, total = per_target_hits(per)
        print(
            f"\nCross-run (fit calib -> verify, k={args.k}, lambda={args.lam:g}): sample err {pct(se)} "
            f"target-mean {pct(tm)} worst target {pct(worst)} {region_tag(hits, total)}"
        )
        for t, want, got, e in per:
            hit = "hit" if region_of(*got) == region_of(*want) else "miss"
            print(
                f"  t{t} want=({want[0]:.2f},{want[1]:.2f}) got=({got[0]:.3f},{got[1]:.3f}) err {pct(e)} "
                f"region {region_of(*want)}->{region_of(*got)} {hit}"
            )

    if args.candidates:
        if cal is not None:
            report_candidates(cal, ver, args.lam)
            report_k_sweep(cal, ver, args.lam)
            report_lambda_sweep(cal, ver, args.k)
        else:
            print("--candidates needs --calib")


if __name__ == "__main__":
    main()

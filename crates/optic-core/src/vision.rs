//! Pure decoders for the ONNX model outputs: YuNet face boxes, Face Landmarker mesh,
//! blendshape MLP, palm detector boxes and hand landmarks.
//!
//! Every decoder takes the [`ModelOutput`] slices exactly as the sessions return them and
//! produces coordinates in the model's input pixel space; the host maps them to image pixels
//! through the crop ROI affine.

use crate::models::ModelOutput;

pub const YUNET_SCORE_THRESHOLD: f32 = 0.6;
pub const YUNET_NMS_THRESHOLD: f32 = 0.3;
pub const YUNET_STRIDES: [usize; 3] = [8, 16, 32];

pub const PALM_SCORE_THRESHOLD: f32 = 0.5;
pub const PALM_NMS_THRESHOLD: f32 = 0.3;
pub const PALM_ANCHOR_COUNT: usize = 2016;
pub const PALM_KEYPOINTS: usize = 7;

pub const FACE_LANDMARK_COUNT: usize = 478;
pub const HAND_LANDMARK_COUNT: usize = 21;
pub const BLENDSHAPE_COUNT: usize = 52;

/// MediaPipe Face Landmarker landmark indices the blendshape MLP reads (146 x,y pairs),
/// in the order of `blendshape_subset.json` from the model repository.
pub const BLENDSHAPE_SUBSET: [usize; 146] = [
    0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65,
    66, 67, 70, 78, 80, 81, 82, 84, 87, 88, 91, 93, 95, 103, 105, 107, 109, 127, 132, 133, 136, 144, 145, 146, 148,
    149, 150, 152, 153, 154, 155, 157, 158, 159, 160, 161, 162, 163, 168, 172, 173, 176, 178, 181, 185, 191, 195, 197, 234, 246,
    249, 251, 263, 267, 269, 270, 276, 282, 283, 284, 285, 288, 291, 293, 295, 296, 297, 300, 308, 310, 311, 312, 314, 317, 318,
    321, 323, 324, 332, 334, 336, 338, 356, 361, 362, 365, 373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385, 386, 387, 388,
    389, 390, 397, 398, 400, 402, 405, 409, 415, 454, 466, 468, 469, 470, 471, 472, 473, 474, 475, 476, 477,
];

#[inline]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn find<'a>(outputs: &'a [ModelOutput], name: &str) -> Option<&'a ModelOutput> {
    outputs.iter().find(|o| o.name == name)
}

fn output_at(outputs: &[ModelOutput], index: usize, len: usize) -> Option<&[f32]> {
    let out = outputs.get(index)?;
    if out.data.len() < len {
        return None;
    }
    Some(&out.data[..len])
}

// ================= YuNet face detector =================

/// One decoded YuNet face box with its 5 keypoints (right eye, left eye, nose tip, right
/// mouth corner, left mouth corner), in detector input pixels.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FaceDetection {
    pub score: f32,
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub keypoints: [[f32; 2]; 5],
}

impl FaceDetection {
    pub fn width(&self) -> f32 {
        self.x2 - self.x1
    }

    pub fn height(&self) -> f32 {
        self.y2 - self.y1
    }

    pub fn center(&self) -> [f32; 2] {
        [(self.x1 + self.x2) * 0.5, (self.y1 + self.y2) * 0.5]
    }

    pub fn area(&self) -> f32 {
        self.width().max(0.0) * self.height().max(0.0)
    }

    pub fn iou(&self, other: &Self) -> f32 {
        box_iou(
            [self.x1, self.y1, self.x2, self.y2],
            [other.x1, other.y1, other.x2, other.y2],
        )
    }
}

/// Decode the 12 YuNet outputs (`cls_s`/`obj_s`/`bbox_s`/`kps_s` for strides 8/16/32) into
/// NMS-filtered face detections. The graph already applies sigmoid to `cls`/`obj`, so the
/// confidence is `sqrt(cls * obj)` as in OpenCV's `FaceDetectorYN`.
pub fn decode_yunet(
    outputs: &[ModelOutput],
    input_w: usize,
    input_h: usize,
    score_threshold: f32,
    nms_threshold: f32,
) -> Vec<FaceDetection> {
    let mut dets = Vec::new();
    for stride in YUNET_STRIDES {
        let (Some(cls), Some(obj), Some(bbox), Some(kps)) = (
            find(outputs, &format!("cls_{stride}")),
            find(outputs, &format!("obj_{stride}")),
            find(outputs, &format!("bbox_{stride}")),
            find(outputs, &format!("kps_{stride}")),
        ) else {
            continue;
        };
        let cols = input_w / stride;
        let rows = input_h / stride;
        let n = cols * rows;
        if cls.data.len() < n
            || obj.data.len() < n
            || bbox.data.len() < n * 4
            || kps.data.len() < n * 10
        {
            continue;
        }
        let sf = stride as f32;
        for r in 0..rows {
            for c in 0..cols {
                let idx = r * cols + c;
                let score = (cls.data[idx].clamp(0.0, 1.0) * obj.data[idx].clamp(0.0, 1.0)).sqrt();
                if !score.is_finite() || score < score_threshold {
                    continue;
                }
                let b = &bbox.data[idx * 4..idx * 4 + 4];
                let cx = (b[0] + c as f32) * sf;
                let cy = (b[1] + r as f32) * sf;
                let w = b[2].exp() * sf;
                let h = b[3].exp() * sf;
                let k = &kps.data[idx * 10..idx * 10 + 10];
                if ![cx, cy, w, h].iter().all(|v| v.is_finite()) || !k.iter().all(|v| v.is_finite()) {
                    continue;
                }
                let mut keypoints = [[0.0f32; 2]; 5];
                for (j, kp) in keypoints.iter_mut().enumerate() {
                    *kp = [
                        (k[2 * j] + c as f32) * sf,
                        (k[2 * j + 1] + r as f32) * sf,
                    ];
                }
                dets.push(FaceDetection {
                    score,
                    x1: (cx - w * 0.5).clamp(0.0, input_w as f32),
                    y1: (cy - h * 0.5).clamp(0.0, input_h as f32),
                    x2: (cx + w * 0.5).clamp(0.0, input_w as f32),
                    y2: (cy + h * 0.5).clamp(0.0, input_h as f32),
                    keypoints,
                });
            }
        }
    }
    nms_faces(dets, nms_threshold)
}

fn nms_faces(mut dets: Vec<FaceDetection>, threshold: f32) -> Vec<FaceDetection> {
    dets.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<FaceDetection> = Vec::with_capacity(dets.len().min(8));
    for det in dets {
        if kept.iter().all(|k| det.iou(k) < threshold) {
            kept.push(det);
        }
    }
    kept
}

// ================= Face Landmarker + blendshapes =================

/// Decoded Face Landmarker output: 478 landmarks `(x, y, z)` in crop pixels plus the face
/// presence probability.
#[derive(Clone, Debug)]
pub struct FaceMesh {
    pub landmarks: [[f32; 3]; FACE_LANDMARK_COUNT],
    pub presence: f32,
    /// Second scalar head of the model (`Identity_2`), kept for diagnostics.
    pub aux: f32,
}

/// `Identity` = 478 x (x,y,z) in crop pixels, `Identity_1` = presence logit, `Identity_2` =
/// auxiliary scalar.
pub fn decode_face_landmarker(outputs: &[ModelOutput]) -> Option<FaceMesh> {
    let pts = output_at(outputs, 0, FACE_LANDMARK_COUNT * 3)?;
    if !pts.iter().all(|v| v.is_finite()) {
        return None;
    }
    let mut landmarks = [[0.0f32; 3]; FACE_LANDMARK_COUNT];
    for (i, lm) in landmarks.iter_mut().enumerate() {
        *lm = [pts[i * 3], pts[i * 3 + 1], pts[i * 3 + 2]];
    }
    let presence = sigmoid(*outputs.get(1)?.data.first()?);
    if !presence.is_finite() {
        return None;
    }
    let aux = outputs
        .get(2)
        .and_then(|o| o.data.first().copied())
        .map(sigmoid)
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);
    Some(FaceMesh {
        landmarks,
        presence,
        aux,
    })
}

/// Number of landmarks the 192x192 FaceMesh model outputs (no iris slots).
pub const FACE_MESH_192_COUNT: usize = 468;

/// Eye contour landmark indices of the subject's right eye (image-left on an unmirrored frame).
pub const EYE_CONTOUR_RIGHT: [usize; 16] = [
    33, 7, 163, 144, 145, 153, 154, 155, 133, 173, 157, 158, 159, 160, 161, 246,
];
/// Eye contour landmark indices of the subject's left eye (image-right).
pub const EYE_CONTOUR_LEFT: [usize; 16] = [
    263, 249, 390, 373, 374, 380, 381, 382, 362, 398, 384, 385, 386, 387, 388, 466,
];

/// `landmarks` = 468 x (x,y,z) in crop pixels, `score` = presence logit. The ten iris slots
/// (468..478) stay zero until the classical iris detector fills them.
pub fn decode_face_mesh_192(outputs: &[ModelOutput]) -> Option<FaceMesh> {
    let pts = output_at(outputs, 0, FACE_MESH_192_COUNT * 3)?;
    if !pts.iter().all(|v| v.is_finite()) {
        return None;
    }
    let mut landmarks = [[0.0f32; 3]; FACE_LANDMARK_COUNT];
    for (i, lm) in landmarks.iter_mut().take(FACE_MESH_192_COUNT).enumerate() {
        *lm = [pts[i * 3], pts[i * 3 + 1], pts[i * 3 + 2]];
    }
    let presence = sigmoid(*outputs.get(1)?.data.first()?);
    if !presence.is_finite() {
        return None;
    }
    Some(FaceMesh {
        landmarks,
        presence,
        aux: 0.0,
    })
}

/// Classical iris/pupil estimate for one eye in image pixels.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct IrisCentre {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
}

/// Darkest-region centroid inside the central part of an eye crop defined by the 16 eye-contour
/// landmarks (mirrors the offline prototype: 96x96 bilinear crop, 12th-percentile threshold on
/// the central 50% x 40% region, contrast gate for closed eyes).
pub fn iris_centre_from_luma<F: Fn(usize, usize) -> f32>(
    luma_at: &F,
    width: usize,
    height: usize,
    contour: &[[f32; 2]; 16],
) -> Option<IrisCentre> {
    const GRID: usize = 96;
    const DARK_FRACTION: f32 = 0.12;
    const MIN_CONTRAST: f32 = 8.0;
    if width == 0 || height == 0 {
        return None;
    }
    let (mut x0, mut x1, mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
    for p in contour {
        if !p[0].is_finite() || !p[1].is_finite() {
            return None;
        }
        x0 = x0.min(p[0]);
        x1 = x1.max(p[0]);
        y0 = y0.min(p[1]);
        y1 = y1.max(p[1]);
    }
    let ex = (x0 + x1) * 0.5;
    let ey = (y0 + y1) * 0.5;
    let side = 2.3 * (x1 - x0).max(y1 - y0);
    if !side.is_finite() || side <= 4.0 {
        return None;
    }
    let bx0 = ex - side * 0.5;
    let by0 = ey - side * 0.5;
    let step = side / GRID as f32;
    let mut grid = [0.0f32; GRID * GRID];
    for gy in 0..GRID {
        let fy = by0 + (gy as f32 + 0.5) * step;
        for gx in 0..GRID {
            let fx = bx0 + (gx as f32 + 0.5) * step;
            grid[gy * GRID + gx] = sample_luma_bilinear(luma_at, width, height, fx, fy);
        }
    }
    let r0 = (GRID as f32 * 0.3) as usize;
    let r1 = (GRID as f32 * 0.7) as usize;
    let c0 = (GRID as f32 * 0.25) as usize;
    let c1 = (GRID as f32 * 0.75) as usize;
    let n = (r1 - r0) * (c1 - c0);
    if n == 0 {
        return None;
    }
    let mut vals = Vec::with_capacity(n);
    for r in r0..r1 {
        for c in c0..c1 {
            vals.push(grid[r * GRID + c]);
        }
    }
    vals.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    let k = ((n as f32 * DARK_FRACTION) as usize).min(n - 1);
    let thr = vals[k];
    let (mut sum_x, mut sum_y, mut cnt, mut dark_sum, mut all_sum) = (0.0f32, 0.0f32, 0usize, 0.0f32, 0.0f32);
    for r in r0..r1 {
        for c in c0..c1 {
            let val = grid[r * GRID + c];
            all_sum += val;
            if val <= thr {
                sum_x += c as f32;
                sum_y += r as f32;
                cnt += 1;
                dark_sum += val;
            }
        }
    }
    if cnt < 12 {
        return None;
    }
    let contrast = all_sum / n as f32 - dark_sum / cnt as f32;
    if !contrast.is_finite() || contrast < MIN_CONTRAST {
        return None;
    }
    let cx = sum_x / cnt as f32;
    let cy = sum_y / cnt as f32;
    let x = bx0 + (cx + 0.5) * step;
    let y = by0 + (cy + 0.5) * step;
    let radius = ((cnt as f32) * step * step / core::f32::consts::PI).sqrt().clamp(1.5, 30.0);
    if !x.is_finite() || !y.is_finite() || !radius.is_finite() {
        return None;
    }
    Some(IrisCentre { x, y, radius })
}

fn sample_luma_bilinear<F: Fn(usize, usize) -> f32>(
    luma_at: &F,
    width: usize,
    height: usize,
    x: f32,
    y: f32,
) -> f32 {
    let max_x = (width - 1) as f32;
    let max_y = (height - 1) as f32;
    let x = x.clamp(0.0, max_x);
    let y = y.clamp(0.0, max_y);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let top = luma_at(x0, y0) * (1.0 - fx) + luma_at(x1, y0) * fx;
    let bottom = luma_at(x0, y1) * (1.0 - fx) + luma_at(x1, y1) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Fill the ten iris slots (468..478) of an image-pixel landmark array from the classical iris
/// estimates: centre plus a four-point ring at the estimated radius (feeds the blendshape MLP).
pub fn fill_synthetic_iris(
    landmarks: &mut [[f32; 3]; FACE_LANDMARK_COUNT],
    right: IrisCentre,
    left: IrisCentre,
) {
    // Same order as the 478-point model: centre, right, top, left, bottom.
    for (base, c) in [(468usize, right), (473usize, left)] {
        landmarks[base] = [c.x, c.y, 0.0];
        landmarks[base + 1] = [c.x + c.radius, c.y, 0.0];
        landmarks[base + 2] = [c.x, c.y - c.radius, 0.0];
        landmarks[base + 3] = [c.x - c.radius, c.y, 0.0];
        landmarks[base + 4] = [c.x, c.y + c.radius, 0.0];
    }
}

/// Eye openness (lid aperture ratio) of one eye contour in image pixels: the extent of the
/// 16 contour points perpendicular to the corner-to-corner axis divided by that axis length.
/// Roughly 0.25-0.40 for an open eye and below ~0.12 when the lids are closed.
pub fn eye_openness(
    landmarks: &[[f32; 3]; FACE_LANDMARK_COUNT],
    contour: &[usize; 16],
) -> Option<f32> {
    let a = landmarks[contour[0]];
    let b = landmarks[contour[8]];
    if !a.iter().chain(b.iter()).all(|v| v.is_finite()) {
        return None;
    }
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let width = (dx * dx + dy * dy).sqrt();
    if !width.is_finite() || width < 1.0 {
        return None;
    }
    let nx = -dy / width;
    let ny = dx / width;
    let mx = (a[0] + b[0]) * 0.5;
    let my = (a[1] + b[1]) * 0.5;
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for &idx in contour {
        let p = landmarks[idx];
        if !p[0].is_finite() || !p[1].is_finite() {
            return None;
        }
        let d = (p[0] - mx) * nx + (p[1] - my) * ny;
        lo = lo.min(d);
        hi = hi.max(d);
    }
    let ratio = (hi - lo) / width;
    if ratio.is_finite() && ratio >= 0.0 {
        Some(ratio)
    } else {
        None
    }
}

/// Classic Eye Aspect Ratio over the central eyelid pairs of a 16-point eye contour:
/// mean vertical distance of (144,160), (145,159), (153,161), (154,158) divided by the
/// corner-to-corner distance (33,133). More sensitive to lid closure than the bounding box
/// extent used by `eye_openness`.
pub fn eye_aspect_ratio(
    landmarks: &[[f32; 3]; FACE_LANDMARK_COUNT],
    contour: &[usize; 16],
) -> Option<f32> {
    let dist = |a: usize, b: usize| -> Option<f32> {
        let p = landmarks[contour[a]];
        let q = landmarks[contour[b]];
        if !p[0].is_finite() || !p[1].is_finite() || !q[0].is_finite() || !q[1].is_finite() {
            return None;
        }
        Some(((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt())
    };
    let width = dist(0, 8)?;
    if width < 1.0 {
        return None;
    }
    let mut vertical = 0.0f32;
    for &(a, b) in &[(3usize, 13usize), (4, 12), (5, 14), (6, 11)] {
        vertical += dist(a, b)?;
    }
    let ratio = vertical / (4.0 * width);
    if ratio.is_finite() && ratio >= 0.0 {
        Some(ratio)
    } else {
        None
    }
}

/// Empirical blink-gate thresholds measured on the reference 720p camera (open eyes:
/// openness 0.28-0.36 and blendshape eyeBlink 0.09-0.24; closed eyes: openness 0.20-0.25 and
/// eyeBlink 0.23-0.38): very low openness alone, low openness combined with a moderate blink
/// score, or a very high blink score alone.
pub const BLINK_EAR_CLOSED: f32 = 0.20;
pub const BLINK_EAR_PARTIAL: f32 = 0.27;
pub const BLINK_SCORE_PARTIAL: f32 = 0.22;
pub const BLINK_SCORE_CLOSED: f32 = 0.55;

/// True when the geometric lid aperture and/or the blendshape blink score say the eyes are
/// closed. `ear` is the minimum openness of the two eyes when both contours were available.
pub fn blink_gated(ear: Option<f32>, blink_score: f32) -> bool {
    blink_gated_with_thresholds(ear, blink_score, BLINK_EAR_CLOSED, BLINK_EAR_PARTIAL)
}

/// Same gate with caller-supplied closed/partial openness thresholds (used by the adaptive
/// baseline); the blendshape thresholds stay fixed.
pub fn blink_gated_with_thresholds(
    ear: Option<f32>,
    blink_score: f32,
    closed: f32,
    partial: f32,
) -> bool {
    let score = if blink_score.is_finite() { blink_score } else { 0.0 };
    match ear {
        Some(e) => {
            e < closed
                || (e < partial && score >= BLINK_SCORE_PARTIAL)
                || score >= BLINK_SCORE_CLOSED
        }
        None => score >= BLINK_SCORE_CLOSED,
    }
}

/// Adaptive blink baseline: 80th percentile of recent non-blink openness samples over a ~3 s
/// rolling window (90 frames at 30 fps). A single user's open-eye aperture varies with glasses,
/// distance and anatomy, so the closed-eye threshold scales with their own baseline while the
/// fixed constants remain the fallback until enough samples exist.
pub const BLINK_BASELINE_WINDOW: usize = 90;
pub const BLINK_BASELINE_MIN_SAMPLES: usize = 15;
pub const BLINK_BASELINE_CLOSED_RATIO: f32 = 0.625;
pub const BLINK_BASELINE_PARTIAL_RATIO: f32 = 0.84375;
pub const BLINK_EAR_CLOSED_MIN: f32 = 0.17;
pub const BLINK_EAR_CLOSED_MAX: f32 = 0.25;
pub const BLINK_EAR_PARTIAL_MIN: f32 = 0.24;
pub const BLINK_EAR_PARTIAL_MAX: f32 = 0.34;

#[derive(Clone, Debug)]
pub struct BlinkBaseline {
    samples: [f32; BLINK_BASELINE_WINDOW],
    len: usize,
    next: usize,
}

impl Default for BlinkBaseline {
    fn default() -> Self {
        Self::new()
    }
}

impl BlinkBaseline {
    pub fn new() -> Self {
        Self {
            samples: [0.0; BLINK_BASELINE_WINDOW],
            len: 0,
            next: 0,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.next = 0;
    }

    pub fn push(&mut self, ear: f32) {
        if !ear.is_finite() || ear <= 0.0 {
            return;
        }
        self.samples[self.next] = ear;
        self.next = (self.next + 1) % BLINK_BASELINE_WINDOW;
        if self.len < BLINK_BASELINE_WINDOW {
            self.len += 1;
        }
    }

    /// 80th percentile of the window, or `None` until enough samples have been collected.
    pub fn baseline(&self) -> Option<f32> {
        if self.len < BLINK_BASELINE_MIN_SAMPLES {
            return None;
        }
        let mut sorted = [0.0f32; BLINK_BASELINE_WINDOW];
        sorted[..self.len].copy_from_slice(&self.samples[..self.len]);
        for i in 1..self.len {
            let v = sorted[i];
            let mut j = i;
            while j > 0 && sorted[j - 1] > v {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = v;
        }
        let idx = ((self.len - 1) * 80) / 100;
        Some(sorted[idx])
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Closed-eye openness threshold derived from a baseline, clamped so an unusual face geometry
/// cannot collapse or inflate the gate.
pub fn blink_closed_threshold(baseline: Option<f32>) -> f32 {
    match baseline {
        Some(b) if b.is_finite() && b > 0.0 => {
            (b * BLINK_BASELINE_CLOSED_RATIO).clamp(BLINK_EAR_CLOSED_MIN, BLINK_EAR_CLOSED_MAX)
        }
        _ => BLINK_EAR_CLOSED,
    }
}

/// Partial-openness threshold derived from a baseline, clamped to the validated range.
pub fn blink_partial_threshold(baseline: Option<f32>) -> f32 {
    match baseline {
        Some(b) if b.is_finite() && b > 0.0 => {
            (b * BLINK_BASELINE_PARTIAL_RATIO).clamp(BLINK_EAR_PARTIAL_MIN, BLINK_EAR_PARTIAL_MAX)
        }
        _ => BLINK_EAR_PARTIAL,
    }
}

/// Blink gate using an adaptive baseline when available; falls back to the fixed thresholds.
pub fn blink_gated_adaptive(ear: Option<f32>, blink_score: f32, baseline: Option<f32>) -> bool {
    blink_gated_with_thresholds(
        ear,
        blink_score,
        blink_closed_threshold(baseline),
        blink_partial_threshold(baseline),
    )
}

/// Build the `[1, 146, 2]` blendshape MLP input from image-pixel landmarks.
pub fn blendshape_input(landmarks_img: &[[f32; 3]; FACE_LANDMARK_COUNT]) -> [f32; 146 * 2] {
    let mut input = [0.0f32; 146 * 2];
    for (i, &idx) in BLENDSHAPE_SUBSET.iter().enumerate() {
        input[i * 2] = landmarks_img[idx][0];
        input[i * 2 + 1] = landmarks_img[idx][1];
    }
    input
}

/// `StatefulPartitionedCall:0` = 52 blendshape scores already in `[0, 1]`.
pub fn decode_blendshapes(outputs: &[ModelOutput]) -> [f32; BLENDSHAPE_COUNT] {
    let mut scores = [0.0f32; BLENDSHAPE_COUNT];
    if let Some(out) = outputs.first() {
        for (i, s) in scores.iter_mut().enumerate() {
            let v = out.data.get(i).copied().unwrap_or(0.0);
            *s = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        }
    }
    scores
}

/// Brow / eyelid blendshape channels (MediaPipe / ARKit order).
pub const BS_BROW_INNER_UP: usize = 3;
pub const BS_BROW_OUTER_UP_LEFT: usize = 4;
pub const BS_BROW_OUTER_UP_RIGHT: usize = 5;
pub const BS_EYE_BLINK_LEFT: usize = 9;
pub const BS_EYE_BLINK_RIGHT: usize = 10;
pub const BS_EYE_SQUINT_LEFT: usize = 19;
pub const BS_EYE_SQUINT_RIGHT: usize = 20;

/// Eye-look blendshape channels (MediaPipe / ARKit order).
pub const BS_EYE_LOOK_DOWN_LEFT: usize = 11;
pub const BS_EYE_LOOK_DOWN_RIGHT: usize = 12;
pub const BS_EYE_LOOK_IN_LEFT: usize = 13;
pub const BS_EYE_LOOK_IN_RIGHT: usize = 14;
pub const BS_EYE_LOOK_OUT_LEFT: usize = 15;
pub const BS_EYE_LOOK_OUT_RIGHT: usize = 16;
pub const BS_EYE_LOOK_UP_LEFT: usize = 17;
pub const BS_EYE_LOOK_UP_RIGHT: usize = 18;

/// Eye-in-head gaze proxy from the blendshape eye-look channels:
/// `[horizontal (+ = subject's right), vertical (+ = up)]`.
///
/// The iris landmarks under-report vertical gaze because the eyelids follow the iris; the
/// blendshape regressors are trained on gaze and keep a usable vertical signal.
pub fn blendshape_gaze(blendshapes: &[f32; BLENDSHAPE_COUNT]) -> [f32; 2] {
    [
        (blendshapes[BS_EYE_LOOK_IN_LEFT] + blendshapes[BS_EYE_LOOK_OUT_RIGHT])
            - (blendshapes[BS_EYE_LOOK_IN_RIGHT] + blendshapes[BS_EYE_LOOK_OUT_LEFT]),
        (blendshapes[BS_EYE_LOOK_UP_LEFT] + blendshapes[BS_EYE_LOOK_UP_RIGHT])
            - (blendshapes[BS_EYE_LOOK_DOWN_LEFT] + blendshapes[BS_EYE_LOOK_DOWN_RIGHT]),
    ]
}

/// Calibration blend features `[look_x, look_y, blink, squint, brow]`.
///
/// The eyelids follow the iris, so the lid aperture (`blink`, `squint`) and brow lift carry
/// vertical information that the iris landmarks lose.
pub fn blendshape_calib_features(blendshapes: &[f32; BLENDSHAPE_COUNT]) -> [f32; 5] {
    let gaze = blendshape_gaze(blendshapes);
    [
        gaze[0],
        gaze[1],
        0.5 * (blendshapes[BS_EYE_BLINK_LEFT] + blendshapes[BS_EYE_BLINK_RIGHT]),
        0.5 * (blendshapes[BS_EYE_SQUINT_LEFT] + blendshapes[BS_EYE_SQUINT_RIGHT]),
        (blendshapes[BS_BROW_INNER_UP]
            + blendshapes[BS_BROW_OUTER_UP_LEFT]
            + blendshapes[BS_BROW_OUTER_UP_RIGHT])
            / 3.0,
    ]
}

// ================= Palm detector =================

/// One decoded palm box with its 7 keypoints, in detector input pixels.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PalmDetection {
    pub score: f32,
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub keypoints: [[f32; 2]; PALM_KEYPOINTS],
}

impl PalmDetection {
    pub fn center(&self) -> [f32; 2] {
        [(self.x1 + self.x2) * 0.5, (self.y1 + self.y2) * 0.5]
    }

    pub fn iou(&self, other: &Self) -> f32 {
        box_iou(
            [self.x1, self.y1, self.x2, self.y2],
            [other.x1, other.y1, other.x2, other.y2],
        )
    }
}

/// Anchor `(cx, cy)` for output row `index`, normalised to `[0, 1]` of the detector input:
/// 24x24 cells with 2 anchors (stride 8) followed by 12x12 cells with 6 anchors (stride 16).
pub fn palm_anchor(index: usize) -> [f32; 2] {
    const S8_CELLS: usize = 24 * 24 * 2;
    if index < S8_CELLS {
        let cell = index / 2;
        let col = cell % 24;
        let row = cell / 24;
        [(col as f32 + 0.5) / 24.0, (row as f32 + 0.5) / 24.0]
    } else {
        let cell = (index - S8_CELLS) / 6;
        let col = cell % 12;
        let row = cell / 12;
        [(col as f32 + 0.5) / 12.0, (row as f32 + 0.5) / 12.0]
    }
}

/// Decode the palm detector outputs (`Identity` = 2016 x 18 regressors, `Identity_1` = 2016
/// logits) into NMS-filtered boxes in detector input pixels.
pub fn decode_palm(
    outputs: &[ModelOutput],
    input_size: usize,
    score_threshold: f32,
    nms_threshold: f32,
) -> Vec<PalmDetection> {
    let (Some(reg), Some(cls)) = (outputs.first(), outputs.get(1)) else {
        return Vec::new();
    };
    let n = (reg.data.len() / 18)
        .min(cls.data.len())
        .min(PALM_ANCHOR_COUNT);
    let scale = input_size as f32;
    let mut dets = Vec::new();
    for i in 0..n {
        let score = sigmoid(cls.data[i]);
        if !score.is_finite() || score < score_threshold {
            continue;
        }
        let r = &reg.data[i * 18..i * 18 + 18];
        if !r.iter().all(|v| v.is_finite()) {
            continue;
        }
        let anchor = palm_anchor(i);
        let cx = r[0] / scale;
        let cy = r[1] / scale;
        let w = r[2] / scale;
        let h = r[3] / scale;
        let mut keypoints = [[0.0f32; 2]; PALM_KEYPOINTS];
        for (j, kp) in keypoints.iter_mut().enumerate() {
            *kp = [
                (r[4 + 2 * j] / scale + anchor[0]) * scale,
                (r[4 + 2 * j + 1] / scale + anchor[1]) * scale,
            ];
        }
        dets.push(PalmDetection {
            score,
            x1: (cx - w * 0.5 + anchor[0]) * scale,
            y1: (cy - h * 0.5 + anchor[1]) * scale,
            x2: (cx + w * 0.5 + anchor[0]) * scale,
            y2: (cy + h * 0.5 + anchor[1]) * scale,
            keypoints,
        });
    }
    dets.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<PalmDetection> = Vec::with_capacity(dets.len().min(4));
    for det in dets {
        if kept.iter().all(|k| det.iou(k) < nms_threshold) {
            kept.push(det);
        }
    }
    kept
}

// ================= Hand landmarker =================

/// Decoded hand landmarker output: 21 landmarks in 224 px crop coordinates, 21 metric world
/// landmarks, presence confidence and the model's handedness score (`> 0.5` = the subject's
/// right hand on unmirrored frames).
#[derive(Clone, Debug)]
pub struct HandResult {
    pub landmarks: [[f32; 3]; HAND_LANDMARK_COUNT],
    pub world: [[f32; 3]; HAND_LANDMARK_COUNT],
    pub confidence: f32,
    pub handedness: f32,
}

/// `Identity` = 21 x (x,y,z) in 224 px crop space, `Identity_1` = presence confidence,
/// `Identity_2` = handedness score, `Identity_3` = 21 metric world landmarks.
pub fn decode_hand_landmarker(outputs: &[ModelOutput]) -> Option<HandResult> {
    let lm = output_at(outputs, 0, HAND_LANDMARK_COUNT * 3)?;
    let world = output_at(outputs, 3, HAND_LANDMARK_COUNT * 3)?;
    if !lm.iter().all(|v| v.is_finite()) || !world.iter().all(|v| v.is_finite()) {
        return None;
    }
    let confidence = *outputs.get(1)?.data.first()?;
    let handedness = *outputs.get(2)?.data.first()?;
    if !confidence.is_finite() || !handedness.is_finite() {
        return None;
    }
    let mut landmarks = [[0.0f32; 3]; HAND_LANDMARK_COUNT];
    let mut world_lm = [[0.0f32; 3]; HAND_LANDMARK_COUNT];
    for i in 0..HAND_LANDMARK_COUNT {
        landmarks[i] = [lm[i * 3], lm[i * 3 + 1], lm[i * 3 + 2]];
        world_lm[i] = [world[i * 3], world[i * 3 + 1], world[i * 3 + 2]];
    }
    Some(HandResult {
        landmarks,
        world: world_lm,
        confidence,
        handedness,
    })
}

/// Whether the hand is the subject's right hand (`handedness` score above 0.5 means "Right").
///
/// The opencv_zoo `handpose_estimation_mediapipe_2023feb` conversion labels the subject's own
/// hand on unmirrored frames (the opencv_zoo demo prints the score without swapping): a real
/// unmirrored frame of the operator's left hand holding a bottle scored 0.021 ("Left"), and the
/// current MediaPipe convention (since v0.10.5) is the same. Mirroring the input would swap it.
pub fn is_right_hand(handedness_score: f32) -> bool {
    handedness_score > 0.5
}

/// Wrist-relative metric joints (`world[i] - world[0]`), as published in `HandTelemetry`.
pub fn wrist_relative(world: &[[f32; 3]; HAND_LANDMARK_COUNT]) -> [[f32; 3]; HAND_LANDMARK_COUNT] {
    let w = world[0];
    let mut out = [[0.0f32; 3]; HAND_LANDMARK_COUNT];
    for (dst, src) in out.iter_mut().zip(world.iter()) {
        *dst = [src[0] - w[0], src[1] - w[1], src[2] - w[2]];
    }
    out
}

fn box_iou(a: [f32; 4], b: [f32; 4]) -> f32 {
    let ix1 = a[0].max(b[0]);
    let iy1 = a[1].max(b[1]);
    let ix2 = a[2].min(b[2]);
    let iy2 = a[3].min(b[3]);
    let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
    let area_a = (a[2] - a[0]).max(0.0) * (a[3] - a[1]).max(0.0);
    let area_b = (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0);
    let union = area_a + area_b - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str, data: Vec<f32>) -> ModelOutput {
        ModelOutput {
            name: name.to_string(),
            dims: vec![1, data.len() as i64],
            data,
        }
    }

    #[test]
    fn eye_openness_and_blink_gate() {
        let mut lm = [[0.0f32; 3]; FACE_LANDMARK_COUNT];
        let contour = EYE_CONTOUR_RIGHT;
        let set = |lm: &mut [[f32; 3]; FACE_LANDMARK_COUNT], idx: usize, x: f32, y: f32| {
            lm[idx] = [x, y, 0.0];
        };
        set(&mut lm, contour[0], 100.0, 50.0);
        set(&mut lm, contour[8], 140.0, 50.0);
        for &idx in &contour[1..8] {
            set(&mut lm, idx, 120.0, 40.0);
        }
        for &idx in &contour[9..16] {
            set(&mut lm, idx, 120.0, 60.0);
        }
        let open = eye_openness(&lm, &contour).expect("open");
        assert!((open - 0.5).abs() < 1e-4, "open {open}");
        assert!(!blink_gated(Some(open), 0.2));
        assert!(blink_gated(Some(0.05), 0.2));
        assert!(blink_gated(Some(open), 0.7));
        assert!(blink_gated(Some(0.24), 0.25));
        assert!(!blink_gated(Some(0.24), 0.10));
        assert!(!blink_gated(Some(0.30), 0.35));
        assert!(blink_gated(None, 0.60));
        assert!(!blink_gated(None, 0.30));
        for &idx in &contour[1..8] {
            set(&mut lm, idx, 120.0, 51.0);
        }
        for &idx in &contour[9..16] {
            set(&mut lm, idx, 120.0, 51.0);
        }
        let closed = eye_openness(&lm, &contour).expect("closed");
        assert!(closed < 0.1, "closed {closed}");
        assert!(blink_gated(Some(closed), 0.0));
        lm[contour[3]] = [f32::NAN, 0.0, 0.0];
        assert_eq!(eye_openness(&lm, &contour), None);
    }

    #[test]
    fn blink_baseline_adapts_closed_threshold_and_gates() {
        let mut b = BlinkBaseline::new();
        assert!(b.is_empty());
        assert_eq!(b.baseline(), None);
        assert_eq!(blink_closed_threshold(None), BLINK_EAR_CLOSED);
        for _ in 0..BLINK_BASELINE_MIN_SAMPLES - 1 {
            b.push(0.32);
        }
        assert_eq!(b.baseline(), None);
        b.push(0.32);
        let base = b.baseline().expect("baseline");
        assert!((base - 0.32).abs() < 1e-5);
        let closed = blink_closed_threshold(Some(base));
        assert!((closed - 0.20).abs() < 0.005, "closed {closed}");
        assert!(!blink_gated_adaptive(Some(0.30), 0.10, Some(base)));
        assert!(blink_gated_adaptive(Some(0.19), 0.10, Some(base)));
        // A lower open-eye baseline scales the closed threshold down.
        assert!(!blink_gated_adaptive(Some(0.19), 0.10, Some(0.22)));
        assert!(blink_gated_adaptive(Some(0.16), 0.10, Some(0.22)));
        // Clamps keep unusual baselines inside the validated range.
        assert!((blink_closed_threshold(Some(0.10)) - BLINK_EAR_CLOSED_MIN).abs() < 1e-6);
        assert!((blink_closed_threshold(Some(0.40)) - BLINK_EAR_CLOSED_MAX).abs() < 1e-6);
        // A blink score above the partial threshold still gates at the partial openness.
        assert!(blink_gated_adaptive(Some(0.23), 0.25, Some(0.22)));
        assert!(!blink_gated_adaptive(Some(0.24), 0.25, Some(0.22)));
        assert!((blink_partial_threshold(Some(0.32)) - 0.27).abs() < 0.001);
        assert!((blink_partial_threshold(Some(0.50)) - BLINK_EAR_PARTIAL_MAX).abs() < 1e-6);
        assert!((blink_partial_threshold(Some(0.10)) - BLINK_EAR_PARTIAL_MIN).abs() < 1e-6);
        // A higher open-eye baseline still gates a proportionally closed eye.
        assert!(blink_gated_adaptive(Some(0.28), 0.30, Some(0.37)));
        assert!(!blink_gated_adaptive(Some(0.35), 0.10, Some(0.37)));
        b.clear();
        assert!(b.is_empty());
        assert_eq!(b.baseline(), None);
    }

    #[test]
    fn mesh192_decodes_468_points_and_presence() {
        let mut pts = vec![0.0f32; FACE_MESH_192_COUNT * 3];
        pts[0] = 12.0;
        pts[1] = 34.0;
        pts[2] = 5.0;
        pts[FACE_MESH_192_COUNT * 3 - 3] = 99.0;
        let outputs = vec![output("landmarks", pts), output("score", vec![0.0])];
        let mesh = decode_face_mesh_192(&outputs).expect("decodes");
        assert_eq!(mesh.landmarks[0], [12.0, 34.0, 5.0]);
        assert_eq!(mesh.landmarks[FACE_MESH_192_COUNT - 1][0], 99.0);
        assert_eq!(mesh.landmarks[468], [0.0; 3]);
        assert!((mesh.presence - 0.5).abs() < 1e-6);
        let bad = vec![output("landmarks", vec![f32::NAN; FACE_MESH_192_COUNT * 3]), output("score", vec![0.0])];
        assert!(decode_face_mesh_192(&bad).is_none());
    }

    #[test]
    fn classical_iris_finds_a_dark_disc_inside_the_eye_contour() {
        let (w, h) = (160usize, 120usize);
        let mut img = vec![180.0f32; w * h];
        let (cx, cy, r) = (80.0f32, 60.0f32, 9.0f32);
        for y in 0..h {
            for x in 0..w {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                if d <= r {
                    img[y * w + x] = 40.0;
                }
            }
        }
        let luma_at = |u: usize, v: usize| img[v.min(h - 1) * w + u.min(w - 1)];
        let mut contour = [[0.0f32; 2]; 16];
        for (i, p) in contour.iter_mut().enumerate() {
            let a = i as f32 / 16.0 * core::f32::consts::TAU;
            *p = [cx + 20.0 * a.cos(), cy + 9.0 * a.sin()];
        }
        let iris = iris_centre_from_luma(&luma_at, w, h, &contour).expect("finds iris");
        assert!((iris.x - cx).abs() < 1.5, "x {} vs {}", iris.x, cx);
        assert!((iris.y - cy).abs() < 1.5, "y {} vs {}", iris.y, cy);
        assert!(iris.radius > 3.0 && iris.radius < 10.0, "radius {}", iris.radius);
        // flat image (closed eye / no contrast) is rejected
        let flat = |_: usize, _: usize| 120.0f32;
        assert!(iris_centre_from_luma(&flat, w, h, &contour).is_none());
        let mut filled = [[0.0f32; 3]; FACE_LANDMARK_COUNT];
        fill_synthetic_iris(&mut filled, iris, iris);
        assert_eq!(filled[468][0], iris.x);
        assert_eq!(filled[473][0], iris.x);
        assert_eq!(filled[469][0], iris.x + iris.radius);
        assert_eq!(filled[470][1], iris.y - iris.radius);
        assert_eq!(filled[471][0], iris.x - iris.radius);
        assert_eq!(filled[472][1], iris.y + iris.radius);
        assert_eq!(filled[477][1], iris.y + iris.radius);
    }

    #[test]
    fn yunet_decodes_one_hot_cell_into_a_box() {
        let stride = 16usize;
        let (w, h) = (128usize, 64usize);
        let cols = w / stride;
        let rows = h / stride;
        let n = cols * rows;
        let cell = 3 * cols + 5; // row 3, col 5
        let mut cls = vec![0.0f32; n];
        let mut obj = vec![0.0f32; n];
        let mut bbox = vec![0.0f32; n * 4];
        let mut kps = vec![0.0f32; n * 10];
        cls[cell] = 0.81;
        obj[cell] = 1.0;
        bbox[cell * 4 + 2] = 0.0; // w = exp(0) * 16
        bbox[cell * 4 + 3] = 0.0;
        kps[cell * 10] = 0.25;
        kps[cell * 10 + 1] = -0.25;

        let n8 = (w / 8) * (h / 8);
        let n32 = (w / 32) * (h / 32);
        let outputs = vec![
            output("cls_8", vec![0.0; n8]),
            output("obj_8", vec![0.0; n8]),
            output("bbox_8", vec![0.0; n8 * 4]),
            output("kps_8", vec![0.0; n8 * 10]),
            output("cls_16", cls),
            output("obj_16", obj),
            output("bbox_16", bbox),
            output("kps_16", kps),
            output("cls_32", vec![0.0; n32]),
            output("obj_32", vec![0.0; n32]),
            output("bbox_32", vec![0.0; n32 * 4]),
            output("kps_32", vec![0.0; n32 * 10]),
        ];
        let dets = decode_yunet(&outputs, w, h, 0.6, 0.3);
        assert_eq!(dets.len(), 1);
        let d = dets[0];
        assert!((d.score - 0.9).abs() < 1e-5, "score {}", d.score);
        assert!((d.x1 - (5.0 * 16.0 - 8.0)).abs() < 1e-4, "x1 {}", d.x1);
        assert!((d.y1 - (3.0 * 16.0 - 8.0)).abs() < 1e-4, "y1 {}", d.y1);
        assert!((d.x2 - (5.0 * 16.0 + 8.0)).abs() < 1e-4, "x2 {}", d.x2);
        assert!((d.y2 - (3.0 * 16.0 + 8.0)).abs() < 1e-4, "y2 {}", d.y2);
        assert!((d.keypoints[0][0] - (5.0 + 0.25) * 16.0).abs() < 1e-4);
        assert!((d.keypoints[0][1] - (3.0 - 0.25) * 16.0).abs() < 1e-4);
    }

    #[test]
    fn yunet_nms_keeps_the_highest_score_of_overlapping_boxes() {
        let stride = 16usize;
        let (w, h) = (32usize, 16usize);
        let n = (w / stride) * (h / stride); // 2 cells
        let mut cls = vec![0.0f32; n];
        let mut obj = vec![0.0f32; n];
        let mut bbox = vec![0.0f32; n * 4];
        let kps = vec![0.0f32; n * 10];
        cls[0] = 0.64;
        obj[0] = 1.0;
        cls[1] = 0.81;
        obj[1] = 1.0;
        // Double the box width (32 px) so the two neighbouring boxes overlap by half.
        for cell in 0..n {
            bbox[cell * 4 + 2] = 2.0f32.ln();
        }
        let outputs = vec![
            output("cls_16", cls),
            output("obj_16", obj),
            output("bbox_16", bbox),
            output("kps_16", kps),
        ];
        // Clipped boxes are 24x16, one stride apart -> IoU 0.5 >= 0.3 -> only the best stays.
        let dets = decode_yunet(&outputs, w, h, 0.5, 0.3);
        assert_eq!(dets.len(), 1);
        assert!((dets[0].score - 0.9).abs() < 1e-5);
        // A stricter threshold above the IoU keeps both.
        let both = decode_yunet(&outputs, w, h, 0.5, 0.7);
        assert_eq!(both.len(), 2);
    }

    #[test]
    fn face_landmarker_decodes_mesh_and_presence() {
        let mut pts = vec![0.0f32; FACE_LANDMARK_COUNT * 3];
        pts[0] = 10.0;
        pts[1] = 20.0;
        pts[2] = 3.0;
        pts[3 * 477] = 250.0;
        pts[3 * 477 + 1] = 240.0;
        let outputs = vec![
            output("Identity", pts),
            output("Identity_1", vec![0.0]),
            output("Identity_2", vec![-10.0]),
        ];
        let mesh = decode_face_landmarker(&outputs).unwrap();
        assert_eq!(mesh.landmarks[0], [10.0, 20.0, 3.0]);
        assert_eq!(mesh.landmarks[477], [250.0, 240.0, 0.0]);
        assert!((mesh.presence - 0.5).abs() < 1e-6);
        assert!(mesh.aux < 0.01);
        assert!(decode_face_landmarker(&outputs[..1]).is_none());
        let short = vec![output("Identity", vec![0.0; 10])];
        assert!(decode_face_landmarker(&short).is_none());
    }

    #[test]
    fn blendshape_input_follows_the_subset_order() {
        let mut lm = [[0.0f32; 3]; FACE_LANDMARK_COUNT];
        for (i, p) in lm.iter_mut().enumerate() {
            *p = [i as f32, i as f32 + 0.5, 0.0];
        }
        let input = blendshape_input(&lm);
        assert_eq!(input.len(), 292);
        assert_eq!(input[0], 0.0);
        assert_eq!(input[1], 0.5);
        assert_eq!(input[2], 1.0);
        assert_eq!(input[3], 1.5);
        let last = BLENDSHAPE_SUBSET[145];
        assert_eq!(input[290], last as f32);
        assert_eq!(input[291], last as f32 + 0.5);
        let scores = decode_blendshapes(&[output("StatefulPartitionedCall:0", (0..52).map(|i| i as f32 / 52.0).collect())]);
        assert_eq!(scores.len(), 52);
        assert!((scores[51] - 51.0 / 52.0).abs() < 1e-6);
    }

    #[test]
    fn palm_anchor_grid_matches_the_reference_layout() {
        let a0 = palm_anchor(0);
        assert!((a0[0] - 0.5 / 24.0).abs() < 1e-6 && (a0[1] - 0.5 / 24.0).abs() < 1e-6);
        let a2 = palm_anchor(2);
        assert!((a2[0] - 1.5 / 24.0).abs() < 1e-6 && (a2[1] - 0.5 / 24.0).abs() < 1e-6);
        let a1152 = palm_anchor(1152);
        assert!((a1152[0] - 0.5 / 12.0).abs() < 1e-6 && (a1152[1] - 0.5 / 12.0).abs() < 1e-6);
        let a_last = palm_anchor(PALM_ANCHOR_COUNT - 1);
        assert!((a_last[0] - 11.5 / 12.0).abs() < 1e-6 && (a_last[1] - 11.5 / 12.0).abs() < 1e-6);
    }

    #[test]
    fn palm_decode_scales_deltas_from_the_anchor() {
        let mut reg = vec![0.0f32; PALM_ANCHOR_COUNT * 18];
        let mut cls = vec![-20.0f32; PALM_ANCHOR_COUNT];
        // anchor 0 sits at (0.5/24, 0.5/24); a 96 px box centred on the anchor.
        reg[0] = 0.0;
        reg[1] = 0.0;
        reg[2] = 96.0;
        reg[3] = 96.0;
        reg[4] = 192.0; // keypoint 0 x delta -> +1 normalised
        reg[5] = 0.0;
        cls[0] = 4.0;
        let outputs = vec![output("Identity", reg), output("Identity_1", cls)];
        let dets = decode_palm(&outputs, 192, 0.5, 0.3);
        assert_eq!(dets.len(), 1);
        let d = dets[0];
        let ax = 0.5 / 24.0 * 192.0;
        assert!((d.score - sigmoid(4.0)).abs() < 1e-5);
        assert!((d.x1 - (ax - 48.0)).abs() < 1e-3, "x1 {}", d.x1);
        assert!((d.y1 - (ax - 48.0)).abs() < 1e-3, "y1 {}", d.y1);
        assert!((d.x2 - (ax + 48.0)).abs() < 1e-3, "x2 {}", d.x2);
        assert!((d.y2 - (ax + 48.0)).abs() < 1e-3, "y2 {}", d.y2);
        assert!((d.keypoints[0][0] - (ax + 192.0)).abs() < 1e-3);
        assert!((d.keypoints[0][1] - ax).abs() < 1e-3);
    }

    #[test]
    fn hand_landmarker_decodes_outputs_and_flips_handedness() {
        let lm: Vec<f32> = (0..63).map(|i| i as f32).collect();
        let world: Vec<f32> = (0..63).map(|i| (i as f32) * 0.001).collect();
        let outputs = vec![
            output("Identity", lm),
            output("Identity_1", vec![0.9]),
            output("Identity_2", vec![0.8]),
            output("Identity_3", world),
        ];
        let hand = decode_hand_landmarker(&outputs).unwrap();
        assert_eq!(hand.landmarks[0], [0.0, 1.0, 2.0]);
        assert_eq!(hand.landmarks[20], [60.0, 61.0, 62.0]);
        assert!((hand.confidence - 0.9).abs() < 1e-6);
        assert!((hand.handedness - 0.8).abs() < 1e-6);
        assert!(!is_right_hand(0.2));
        assert!(is_right_hand(0.8));
        let rel = wrist_relative(&hand.world);
        assert_eq!(rel[0], [0.0, 0.0, 0.0]);
        assert!((rel[20][0] - 0.06).abs() < 1e-6);
        assert!(decode_hand_landmarker(&outputs[..3]).is_none());
    }

    #[test]
    fn box_iou_handles_disjoint_and_identical_boxes() {
        assert_eq!(box_iou([0.0, 0.0, 10.0, 10.0], [20.0, 20.0, 30.0, 30.0]), 0.0);
        assert!((box_iou([0.0, 0.0, 10.0, 10.0], [0.0, 0.0, 10.0, 10.0]) - 1.0).abs() < 1e-6);
        assert_eq!(box_iou([0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0]), 0.0);
    }

    #[test]
    fn calib_features_combine_look_lids_and_brows() {
        let mut bs = [0.0f32; BLENDSHAPE_COUNT];
        assert_eq!(blendshape_calib_features(&bs), [0.0; 5]);
        bs[BS_EYE_LOOK_IN_LEFT] = 0.6;
        bs[BS_EYE_LOOK_OUT_RIGHT] = 0.2;
        bs[BS_EYE_LOOK_DOWN_LEFT] = 0.5;
        bs[BS_EYE_BLINK_LEFT] = 0.4;
        bs[BS_EYE_BLINK_RIGHT] = 0.2;
        bs[BS_EYE_SQUINT_LEFT] = 0.3;
        bs[BS_EYE_SQUINT_RIGHT] = 0.1;
        bs[BS_BROW_INNER_UP] = 0.3;
        bs[BS_BROW_OUTER_UP_LEFT] = 0.6;
        bs[BS_BROW_OUTER_UP_RIGHT] = 0.0;
        let f = blendshape_calib_features(&bs);
        assert!((f[0] - 0.8).abs() < 1e-6, "{f:?}");
        assert!((f[1] + 0.5).abs() < 1e-6, "{f:?}");
        assert!((f[2] - 0.3).abs() < 1e-6, "{f:?}");
        assert!((f[3] - 0.2).abs() < 1e-6, "{f:?}");
        assert!((f[4] - 0.3).abs() < 1e-6, "{f:?}");
    }

    #[test]
    fn decoders_reject_or_sanitize_malformed_outputs() {
        // Empty output lists.
        assert!(decode_yunet(&[], 640, 480, 0.5, 0.3).is_empty());
        assert!(decode_face_landmarker(&[]).is_none());
        assert_eq!(decode_blendshapes(&[]), [0.0f32; BLENDSHAPE_COUNT]);
        assert!(decode_palm(&[], 192, 0.5, 0.3).is_empty());
        assert!(decode_hand_landmarker(&[]).is_none());

        // Truncated tensors.
        assert!(decode_face_landmarker(&[output("Identity", vec![0.0; 10])]).is_none());
        let bs = decode_blendshapes(&[output("out", vec![0.5; 3])]);
        assert_eq!(bs[0], 0.5);
        assert_eq!(bs[3], 0.0);
        assert!(decode_hand_landmarker(&[output("a", vec![0.0; 63])]).is_none());

        // YuNet: NaN score must not pass the threshold, NaN box / keypoints are dropped.
        let stride = 16usize;
        let (w, h) = (64usize, 32usize);
        let n = (w / stride) * (h / stride);
        let mut cls = vec![0.0f32; n];
        let mut obj = vec![0.0f32; n];
        let mut bbox = vec![0.0f32; n * 4];
        let kps = vec![0.0f32; n * 10];
        cls[0] = f32::NAN;
        obj[0] = 1.0;
        cls[1] = 1.0;
        obj[1] = 1.0;
        bbox[4] = f32::NAN; // NaN centre in cell 1
        cls[2] = 1.0;
        obj[2] = 1.0; // the only finite, above-threshold cell
        let outputs = vec![
            output("cls_16", cls),
            output("obj_16", obj),
            output("bbox_16", bbox),
            output("kps_16", kps),
        ];
        let dets = decode_yunet(&outputs, w, h, 0.5, 0.3);
        assert_eq!(dets.len(), 1, "only the finite cell survives: {dets:?}");
        assert!(dets[0].score.is_finite() && dets[0].x1.is_finite());

        // Landmarker: NaN landmark or NaN presence logit -> None.
        let mut pts = vec![0.0f32; FACE_LANDMARK_COUNT * 3];
        pts[5] = f32::NAN;
        assert!(decode_face_landmarker(&[output("Identity", pts), output("p", vec![1.0])]).is_none());
        assert!(decode_face_landmarker(&[
            output("Identity", vec![0.0; FACE_LANDMARK_COUNT * 3]),
            output("p", vec![f32::NAN]),
        ])
        .is_none());

        // Blendshapes: NaN -> 0, out-of-range clamped.
        let mut vals = vec![0.25f32; BLENDSHAPE_COUNT];
        vals[0] = f32::NAN;
        vals[1] = 7.0;
        vals[2] = -3.0;
        let bs = decode_blendshapes(&[output("out", vals)]);
        assert_eq!(bs[0], 0.0);
        assert_eq!(bs[1], 1.0);
        assert_eq!(bs[2], 0.0);
        assert_eq!(bs[3], 0.25);

        // Palm: NaN score rejected, NaN regressors dropped.
        let mut reg = vec![0.0f32; PALM_ANCHOR_COUNT * 18];
        let mut pcls = vec![-20.0f32; PALM_ANCHOR_COUNT];
        pcls[0] = f32::NAN;
        pcls[1] = 10.0;
        for v in reg[18..36].iter_mut() {
            *v = f32::NAN;
        }
        pcls[2] = 10.0;
        reg[36 + 2] = 96.0;
        reg[36 + 3] = 96.0;
        let palms = decode_palm(&[output("reg", reg), output("cls", pcls)], 192, 0.5, 0.3);
        assert_eq!(palms.len(), 1, "only the finite anchor survives");
        assert!(palms[0].score.is_finite());

        // Hand landmarker: NaN landmark / confidence / handedness -> None.
        let mut hand = vec![0.0f32; HAND_LANDMARK_COUNT * 3];
        hand[0] = f32::NAN;
        let world = vec![0.0f32; HAND_LANDMARK_COUNT * 3];
        assert!(decode_hand_landmarker(&[
            output("a", hand),
            output("b", vec![1.0]),
            output("c", vec![1.0]),
            output("d", world.clone()),
        ])
        .is_none());
        assert!(decode_hand_landmarker(&[
            output("a", vec![0.0; HAND_LANDMARK_COUNT * 3]),
            output("b", vec![f32::NAN]),
            output("c", vec![1.0]),
            output("d", world.clone()),
        ])
        .is_none());
        assert!(decode_hand_landmarker(&[
            output("a", vec![0.0; HAND_LANDMARK_COUNT * 3]),
            output("b", vec![1.0]),
            output("c", vec![f32::INFINITY]),
            output("d", world),
        ])
        .is_none());
    }
}

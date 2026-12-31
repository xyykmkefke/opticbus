//! Per-frame vision pipeline: modality sessions, NV12 crop, ONNX decode, geometry and
//! telemetry assembly.
//!
//! One `VisionPipeline` owns the `Engine<OrtBackend>` (mutual-exclusion sessions), the
//! crop buffers for the four model input specs and the One Euro filter for the eye centre.
//! `process` is called once per captured NV12 frame with the active modality and returns the
//! `VisionTelemetry` to publish.

use optic_core::engine::{Engine, Roi, TrackAction};
use optic_core::filter::{OneEuroBank, OneEuroParams};
use optic_core::geometry::{
    backproject_eyes, gaze_angles, head_euler_deg, CameraModel, GazeMapping, LM_LEFT_IRIS,
    LM_RIGHT_IRIS,
};
use optic_core::models::ModelOutput;
use optic_core::ort_backend::{OrtBackend, OrtConfig};
use optic_core::pixel::{FrameRef, TensorBuffer, TensorSpec};
use optic_core::vision::{
    blink_closed_threshold, blink_gated_adaptive, blendshape_calib_features, blendshape_input,
    decode_blendshapes, decode_face_landmarker, decode_face_mesh_192, decode_hand_landmarker,
    decode_palm, decode_yunet, eye_openness, fill_synthetic_iris, iris_centre_from_luma,
    is_right_hand, wrist_relative, BlinkBaseline, FaceDetection, FaceMesh, IrisCentre,
    PalmDetection, BLINK_SCORE_PARTIAL, BLENDSHAPE_COUNT, BS_EYE_BLINK_LEFT,
    BS_EYE_BLINK_RIGHT, EYE_CONTOUR_LEFT, EYE_CONTOUR_RIGHT, FACE_LANDMARK_COUNT,
    HAND_LANDMARK_COUNT, PALM_NMS_THRESHOLD, PALM_SCORE_THRESHOLD, YUNET_NMS_THRESHOLD,
    YUNET_SCORE_THRESHOLD,
};
use optic_protocol::{FaceTelemetry, HandTelemetry, Modality, VisionTelemetry};

/// Tracker ROI expansion factors (kept in sync with `RoiTracker`).
pub const FACE_ROI_EXPAND: f32 = optic_core::engine::FACE_ROI_EXPAND;
pub const HAND_ROI_EXPAND: f32 = optic_core::engine::HAND_ROI_EXPAND;

/// Face Landmarker crop side / face box side (MediaPipe's face-landmarker ROI margin).
pub const FACE_CROP_SCALE: f32 = 1.5;
/// Hand Landmarker crop side / rotated palm keypoint bbox (opencv_zoo `HAND_BOX_ENLARGE_FACTOR`).
pub const HAND_CROP_SCALE: f32 = 3.0;
/// Vertical hand-crop shift in palm-bbox heights (opencv_zoo `HAND_BOX_SHIFT_VECTOR`).
pub const HAND_CROP_SHIFT_Y: f32 = -0.4;

/// Presence thresholds below which a landmark result is treated as lost.
pub const FACE_PRESENCE_THRESHOLD: f32 = 0.5;
pub const HAND_PRESENCE_THRESHOLD: f32 = 0.5;

/// Nominal laptop panel geometry for `CameraModel::builtin_offset_mm`.
pub const SCREEN_HEIGHT_MM: f32 = 194.0;
pub const BEZEL_INSET_MM: f32 = 12.0;

fn zero_face() -> FaceTelemetry {
    FaceTelemetry {
        valid: 0,
        confidence: 0.0,
        eye_center_raw_mm: [0.0; 3],
        eye_center_filtered_mm: [0.0; 3],
        head_euler_deg: [0.0; 3],
        gaze_raw_rad: [0.0; 2],
        gaze_screen_uv: [0.0; 2],
        gaze_confidence: 0.0,
        blendshapes: [0.0; BLENDSHAPE_COUNT],
    }
}

/// Zeroed telemetry frame with only the timestamp set.
pub fn empty_telemetry(timestamp_us: u64) -> VisionTelemetry {
    VisionTelemetry {
        timestamp_us,
        e2e_latency_us: 0,
        face_count: 0,
        hand_count: 0,
        intruder_alert: 0,
        _pad0: 0,
        faces: [zero_face(); 4],
        hands: [HandTelemetry {
            valid: 0,
            is_right_hand: 0,
            confidence: 0.0,
            joints_3d: [[0.0; 3]; HAND_LANDMARK_COUNT],
        }; 2],
        raw_face_landmarks: [[0.0; 3]; FACE_LANDMARK_COUNT],
    }
}

/// Fill up to four `FaceTelemetry` slots from detector output, highest score first.
///
/// Only `valid` and `confidence` are set: detector-only faces carry no landmarks, so the
/// geometric fields stay zero. Returns the slots and the number of faces written.
pub fn faces_from_detections(dets: &[FaceDetection]) -> ([FaceTelemetry; 4], u8) {
    let mut faces = [zero_face(); 4];
    let mut count = 0usize;
    for (slot, det) in faces.iter_mut().zip(dets.iter()) {
        slot.valid = 1;
        slot.confidence = det.score;
        count += 1;
    }
    (faces, count as u8)
}

pub fn camera_model(frame_w: usize, frame_h: usize) -> CameraModel {
    CameraModel {
        width: frame_w,
        height: frame_h,
        hfov_deg: CameraModel::DEFAULT_HFOV_DEG,
        ipd_mm: CameraModel::DEFAULT_IPD_MM,
        offset_mm: CameraModel::builtin_offset_mm(SCREEN_HEIGHT_MM, BEZEL_INSET_MM),
    }
}

struct FaceOutcome {
    telemetry: FaceTelemetry,
    landmarks_img: [[f32; 3]; FACE_LANDMARK_COUNT],
    presence: f32,
}

struct HandOutcome {
    telemetry: HandTelemetry,
    confidence: f32,
    handedness: f32,
    /// 21 landmarks mapped to image pixels (diagnostics; not published).
    landmarks_img: [[f32; 3]; HAND_LANDMARK_COUNT],
}

pub struct VisionPipeline {
    engine: Engine<OrtBackend>,
    camera: CameraModel,
    yunet_spec: TensorSpec,
    face_spec: TensorSpec,
    /// `OPTIC_FACE_MODEL=mesh192`: 192 FaceMesh + classical iris instead of the 478 model.
    face_mesh192: bool,
    palm_spec: TensorSpec,
    hand_spec: TensorSpec,
    yunet_buf: TensorBuffer,
    face_buf: TensorBuffer,
    palm_buf: TensorBuffer,
    hand_buf: TensorBuffer,
    eye_filter: OneEuroBank<3>,
    gaze_filter: OneEuroBank<2>,
    last_ts_us: Option<u64>,
    /// Last Guard detect result (all faces, up to four), repeated between 3 Hz detections.
    guard_faces: [FaceTelemetry; 4],
    guard_count: u8,
    /// Extra faces (beyond the operator) from the last HeadEye detection.
    extra_faces: [FaceTelemetry; 3],
    extra_count: u8,
    last_hand: [[f32; 3]; HAND_LANDMARK_COUNT],
    last_hand_handedness: f32,
    /// Microseconds spent in crop kernels on the most recent `process` call.
    pub last_crop_us: u64,
    /// Label of the last tracker action: `skip`, `detect` or `landmark`.
    pub last_action: &'static str,
    /// True when the most recent processed frame was suppressed by the blink/eye-closure gate.
    pub last_lid_closed: bool,
    /// True when the most recent landmarked frame had no usable classical iris result.
    pub last_iris_failed: bool,
    blink_baseline: BlinkBaseline,
    blink_adaptive: bool,
    /// Last backend error seen by `set_modality`, cleared on success.
    pub last_error: Option<String>,
}

/// `OPTIC_BLINK_FIXED=1|on|true` disables the per-user adaptive baseline (fixed thresholds).
fn blink_adaptive_enabled() -> bool {
    match std::env::var("OPTIC_BLINK_FIXED") {
        Ok(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "on" | "true" | "yes"
        ),
        Err(_) => true,
    }
}

fn run_image_on(
    engine: &mut Engine<OrtBackend>,
    model_index: usize,
    input: &[f32],
) -> Option<Vec<ModelOutput>> {
    let model = engine.session_mut()?.get_mut(model_index)?;
    match model.run_image(input) {
        Ok(out) => Some(out),
        Err(err) => {
            eprintln!("model {} failed: {err}", model.file);
            None
        }
    }
}

fn run_tensor_on(
    engine: &mut Engine<OrtBackend>,
    model_index: usize,
    shape: &[i64],
    input: &[f32],
) -> Option<Vec<ModelOutput>> {
    engine.session_mut()?.get_mut(model_index)?.run(shape, input).ok()
}

impl VisionPipeline {
    pub fn new(camera: CameraModel) -> Self {
        let yunet_spec = TensorSpec::yunet_512x288();
        let face_mesh192 = optic_core::models::face_model_is_mesh192();
        let face_spec = if face_mesh192 {
            TensorSpec::face_mesh_192()
        } else {
            TensorSpec::face_landmarker_256()
        };
        let palm_spec = TensorSpec::palm_192();
        let hand_spec = TensorSpec::hand_224();
        Self {
            engine: Engine::new(OrtBackend::new(OrtConfig::default())),
            camera,
            yunet_buf: TensorBuffer::new(yunet_spec.len()),
            face_buf: TensorBuffer::new(face_spec.len()),
            palm_buf: TensorBuffer::new(palm_spec.len()),
            hand_buf: TensorBuffer::new(hand_spec.len()),
            yunet_spec,
            face_spec,
            face_mesh192,
            palm_spec,
            hand_spec,
            eye_filter: OneEuroBank::new(OneEuroParams::EYE_CENTER),
            gaze_filter: OneEuroBank::new(OneEuroParams::GAZE_UV),
            last_ts_us: None,
            guard_faces: [zero_face(); 4],
            guard_count: 0,
            extra_faces: [zero_face(); 3],
            extra_count: 0,
            last_hand: [[0.0; 3]; HAND_LANDMARK_COUNT],
            last_hand_handedness: 0.0,
            last_crop_us: 0,
            last_action: "skip",
            last_lid_closed: false,
            last_iris_failed: false,
            blink_baseline: BlinkBaseline::new(),
            blink_adaptive: blink_adaptive_enabled(),
            last_error: None,
        }
    }

    /// Switch the active modality; drops the old sessions before loading the new ones.
    pub fn set_modality(&mut self, modality: Modality) -> bool {
        if modality == self.engine.active_modality()
            && (modality == Modality::Idle || self.engine.has_session())
        {
            return true;
        }
        match self.engine.set_modality(modality) {
            Ok(()) => {
                self.last_error = None;
                self.eye_filter.reset();
                self.gaze_filter.reset();
                self.guard_faces = [zero_face(); 4];
                self.guard_count = 0;
                self.extra_faces = [zero_face(); 3];
                self.extra_count = 0;
                self.blink_baseline.clear();
                true
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
                false
            }
        }
    }

    pub fn has_session(&self) -> bool {
        self.engine.has_session()
    }

    fn run_tensor(&mut self, model_index: usize, shape: &[i64], input: &[f32]) -> Option<Vec<ModelOutput>> {
        run_tensor_on(&mut self.engine, model_index, shape, input)
    }

    /// Run YuNet on the full frame and return every NMS'd face in image pixels, best first.
    fn detect_faces(&mut self, frame: &FrameRef) -> Vec<FaceDetection> {
        let roi = Roi::new(
            frame.width() as f32 * 0.5,
            frame.height() as f32 * 0.5,
            frame.width() as f32,
            frame.height() as f32,
        );
        let spec = self.yunet_spec;
        if !crop_frame(
            frame,
            &roi,
            &spec,
            self.yunet_buf.as_mut_slice(),
            &mut self.last_crop_us,
        ) {
            return Vec::new();
        }
        let Some(outputs) = run_image_on(&mut self.engine, 0, self.yunet_buf.as_slice()) else {
            return Vec::new();
        };
        let dets = decode_yunet(
            &outputs,
            spec.width,
            spec.height,
            YUNET_SCORE_THRESHOLD,
            YUNET_NMS_THRESHOLD,
        );
        let inv = roi.inverse_affine(spec.width, spec.height);
        dets.into_iter()
            .map(|d| {
                let (x1, y1) = inv.map(d.x1, d.y1);
                let (x2, y2) = inv.map(d.x2, d.y2);
                let mut keypoints = [[0.0f32; 2]; 5];
                for (dst, src) in keypoints.iter_mut().zip(d.keypoints.iter()) {
                    let (x, y) = inv.map(src[0], src[1]);
                    *dst = [x, y];
                }
                FaceDetection {
                    score: d.score,
                    x1,
                    y1,
                    x2,
                    y2,
                    keypoints,
                }
            })
            .collect()
    }

    fn detect_palm(&mut self, frame: &FrameRef) -> Option<PalmDetection> {
        let (w, h) = (frame.width() as f32, frame.height() as f32);
        let side = w.max(h);
        let roi = Roi::new(w * 0.5, h * 0.5, side, side);
        let spec = self.palm_spec;
        if !crop_frame(
            frame,
            &roi,
            &spec,
            self.palm_buf.as_mut_slice(),
            &mut self.last_crop_us,
        ) {
            return None;
        }
        let outputs = run_image_on(&mut self.engine, 0, self.palm_buf.as_slice())?;
        let dets = decode_palm(&outputs, spec.width, PALM_SCORE_THRESHOLD, PALM_NMS_THRESHOLD);
        let best = dets.into_iter().max_by(|a, b| a.score.total_cmp(&b.score))?;
        let inv = roi.inverse_affine(spec.width, spec.height);
        let (x1, y1) = inv.map(best.x1, best.y1);
        let (x2, y2) = inv.map(best.x2, best.y2);
        let mut keypoints = [[0.0f32; 2]; 7];
        for (dst, src) in keypoints.iter_mut().zip(best.keypoints.iter()) {
            let (x, y) = inv.map(src[0], src[1]);
            *dst = [x, y];
        }
        Some(PalmDetection {
            score: best.score,
            x1,
            y1,
            x2,
            y2,
            keypoints,
        })
    }

    fn landmark_face(
        &mut self,
        frame: &FrameRef,
        roi: Roi,
        calibration: Option<&GazeMapping>,
        timestamp_us: u64,
    ) -> Option<FaceOutcome> {
        let spec = self.face_spec;
        if !crop_frame(
            frame,
            &roi,
            &spec,
            self.face_buf.as_mut_slice(),
            &mut self.last_crop_us,
        ) {
            return None;
        }
        let outputs = run_image_on(&mut self.engine, 1, self.face_buf.as_slice())?;
        let mesh: FaceMesh = if self.face_mesh192 {
            decode_face_mesh_192(&outputs)?
        } else {
            decode_face_landmarker(&outputs)?
        };
        if mesh.presence < FACE_PRESENCE_THRESHOLD {
            return None;
        }
        let inv = roi.inverse_affine(spec.width, spec.height);
        let scale = roi.w / spec.width as f32;
        let mut img = [[0.0f32; 3]; FACE_LANDMARK_COUNT];
        for (dst, src) in img.iter_mut().zip(mesh.landmarks.iter()) {
            let (u, v) = inv.map(src[0], src[1]);
            *dst = [u, v, src[2] * scale];
        }
        let eye_open = match (
            eye_openness(&img, &EYE_CONTOUR_RIGHT),
            eye_openness(&img, &EYE_CONTOUR_LEFT),
        ) {
            (Some(a), Some(b)) => Some(a.min(b)),
            _ => None,
        };
        let baseline = if self.blink_adaptive {
            self.blink_baseline.baseline()
        } else {
            None
        };
        let closed_threshold = blink_closed_threshold(baseline);
        let closed_by_ear = eye_open.is_some_and(|e| e < closed_threshold);
        let mut iris_failed = false;
        if self.face_mesh192 {
            if closed_by_ear {
                iris_failed = true;
            } else {
                let contour = |idx: &[usize; 16]| {
                    let mut pts = [[0.0f32; 2]; 16];
                    for (dst, &i) in pts.iter_mut().zip(idx.iter()) {
                        *dst = [img[i][0], img[i][1]];
                    }
                    pts
                };
                let luma_at = |u: usize, v: usize| frame.luma_at(u, v);
                let w = frame.width();
                let h = frame.height();
                let right = iris_centre_from_luma(&luma_at, w, h, &contour(&EYE_CONTOUR_RIGHT));
                let left = iris_centre_from_luma(&luma_at, w, h, &contour(&EYE_CONTOUR_LEFT));
                match (right, left) {
                    (Some(r), Some(l)) => fill_synthetic_iris(&mut img, r, l),
                    _ => iris_failed = true,
                }
            }
        }

        let right_iris = [img[LM_RIGHT_IRIS][0], img[LM_RIGHT_IRIS][1]];
        let left_iris = [img[LM_LEFT_IRIS][0], img[LM_LEFT_IRIS][1]];
        let eye_raw = backproject_eyes(right_iris, left_iris, &self.camera);
        let head = head_euler_deg(&img, &self.camera);
        let gaze = eye_raw.and_then(|eye| gaze_angles(&img, &self.camera, eye[2]));

        if iris_failed {
            // Blink / low contrast: the iris slots are still zero here, so the gaze and eye centre
            // above are invalid, while the PnP head pose still uses the 468 contour landmarks.
            // Give the blendshape MLP eye-centre fallback points instead of (0, 0).
            let centre = |a: usize, b: usize| IrisCentre {
                x: (img[a][0] + img[b][0]) * 0.5,
                y: (img[a][1] + img[b][1]) * 0.5,
                radius: 4.0,
            };
            let right_fallback = centre(33, 133);
            let left_fallback = centre(362, 263);
            fill_synthetic_iris(&mut img, right_fallback, left_fallback);
        }

        let bs_input = blendshape_input(&img);
        let blendshapes = self
            .run_tensor(2, &[1, 146, 2], &bs_input)
            .map(|o| decode_blendshapes(&o))
            .unwrap_or([0.0; BLENDSHAPE_COUNT]);
        let blend = blendshape_calib_features(&blendshapes);
        let blink_score =
            0.5 * (blendshapes[BS_EYE_BLINK_LEFT] + blendshapes[BS_EYE_BLINK_RIGHT]);
        if self.blink_adaptive {
            if let Some(e) = eye_open {
                if blink_score.is_finite() && blink_score < BLINK_SCORE_PARTIAL {
                    self.blink_baseline.push(e);
                }
            }
        }
        let gated = blink_gated_adaptive(eye_open, blink_score, baseline);
        if gated {
            self.last_lid_closed = true;
        }
        self.last_iris_failed = iris_failed;
        let (eye_raw, gaze) = if gated {
            (None, None)
        } else {
            (eye_raw, gaze)
        };

        let dt = match self.last_ts_us {
            Some(prev) if timestamp_us > prev => ((timestamp_us - prev) as f32 / 1_000_000.0).clamp(0.001, 0.1),
            _ => 1.0 / 60.0,
        };
        let eye_filtered = match eye_raw {
            Some(eye) => {
                self.last_ts_us = Some(timestamp_us);
                self.eye_filter.update(&eye, dt)
            }
            None => {
                self.eye_filter.reset();
                [0.0; 3]
            }
        };

        let uv_raw = match (calibration, gaze) {
            (Some(mapping), Some(g)) => Some(mapping.predict(g, head, blend)),
            (None, Some(g)) => Some([
                (0.5 + g[0] * 0.5).clamp(0.0, 1.0),
                (0.5 - g[1] * 0.5).clamp(0.0, 1.0),
            ]),
            _ => None,
        };
        let uv = match uv_raw {
            Some(p) => {
                let f = self.gaze_filter.update(&p, dt);
                Some([f[0].clamp(0.0, 1.0), f[1].clamp(0.0, 1.0)])
            }
            None => {
                self.gaze_filter.reset();
                None
            }
        };

        let face = FaceTelemetry {
            valid: 1,
            confidence: mesh.presence,
            eye_center_raw_mm: eye_raw.unwrap_or([0.0; 3]),
            eye_center_filtered_mm: eye_filtered,
            head_euler_deg: head,
            gaze_raw_rad: gaze.unwrap_or([0.0; 2]),
            gaze_screen_uv: uv.unwrap_or([0.5, 0.5]),
            gaze_confidence: if gaze.is_some() && eye_raw.is_some() {
                mesh.presence
            } else {
                0.0
            },
            blendshapes,
        };
        Some(FaceOutcome {
            telemetry: face,
            landmarks_img: img,
            presence: mesh.presence,
        })
    }

    fn landmark_hand(&mut self, frame: &FrameRef, roi: Roi) -> Option<HandOutcome> {
        let spec = self.hand_spec;
        if !crop_frame(
            frame,
            &roi,
            &spec,
            self.hand_buf.as_mut_slice(),
            &mut self.last_crop_us,
        ) {
            return None;
        }
        let outputs = run_image_on(&mut self.engine, 1, self.hand_buf.as_slice())?;
        let hand = decode_hand_landmarker(&outputs)?;
        if hand.confidence < HAND_PRESENCE_THRESHOLD {
            return None;
        }
        let joints = wrist_relative(&hand.world);
        let telemetry = HandTelemetry {
            valid: 1,
            is_right_hand: u8::from(is_right_hand(hand.handedness)),
            confidence: hand.confidence,
            joints_3d: joints,
        };
        let inv = roi.inverse_affine(spec.width, spec.height);
        let scale = roi.w / spec.width as f32;
        let mut landmarks_img = [[0.0f32; 3]; HAND_LANDMARK_COUNT];
        for (dst, src) in landmarks_img.iter_mut().zip(hand.landmarks.iter()) {
            let (u, v) = inv.map(src[0], src[1]);
            *dst = [u, v, src[2] * scale];
        }
        Some(HandOutcome {
            telemetry,
            confidence: hand.confidence,
            handedness: hand.handedness,
            landmarks_img,
        })
    }

    /// Last hand landmarks in image pixels (diagnostics for the offline `--nv12` mode).
    pub fn last_hand_landmarks(&self) -> [[f32; 3]; HAND_LANDMARK_COUNT] {
        self.last_hand
    }

    /// Raw handedness score of the last hand landmark result (`> 0.5` = model says "Right").
    pub fn last_hand_handedness(&self) -> f32 {
        self.last_hand_handedness
    }

    /// Run one captured frame through the pipeline and return the telemetry to publish.
    pub fn process(
        &mut self,
        frame: &FrameRef,
        modality: Modality,
        timestamp_us: u64,
        calibration: Option<&GazeMapping>,
    ) -> VisionTelemetry {
        self.last_crop_us = 0;
        self.last_lid_closed = false;
        self.last_iris_failed = false;
        let mut tele = empty_telemetry(timestamp_us);
        let action = self.engine.frame_action();
        self.last_action = match action {
            TrackAction::Skip => "skip",
            TrackAction::Detect => "detect",
            TrackAction::Landmark { .. } => "landmark",
        };
        match action {
            TrackAction::Skip => {
                if modality == Modality::Guard {
                    tele.faces = self.guard_faces;
                    tele.face_count = self.guard_count;
                    tele.intruder_alert = u8::from(self.guard_count > 0);
                } else if modality == Modality::HeadEye {
                    for i in 0..self.extra_count as usize {
                        tele.faces[1 + i] = self.extra_faces[i];
                    }
                    tele.face_count = self.extra_count;
                }
            }
            TrackAction::Detect => match modality {
                Modality::Guard | Modality::HeadEye => {
                    let dets = self.detect_faces(frame);
                    let roi = dets.first().map(face_roi_from_box);
                    let score = dets.first().map(|d| d.score).unwrap_or(0.0);
                    self.engine.tracker_mut().on_detect(roi, score);
                    if modality == Modality::Guard {
                        let (faces, count) = faces_from_detections(&dets);
                        self.guard_faces = faces;
                        self.guard_count = count;
                        tele.faces = faces;
                        tele.face_count = count;
                        tele.intruder_alert = u8::from(count > 0);
                    } else {
                        let (extras, extra_count) = faces_from_detections(
                            dets.get(1..).unwrap_or(&[]),
                        );
                        self.extra_faces = [extras[0], extras[1], extras[2]];
                        self.extra_count = extra_count.min(3);
                        if let Some(roi) = roi {
                            let crop_roi = roi.expand(FACE_ROI_EXPAND);
                            match self.landmark_face(frame, crop_roi, calibration, timestamp_us) {
                                Some(outcome) => {
                                    let tracked = face_roi_from_mesh(&outcome.landmarks_img);
                                    self.engine
                                        .tracker_mut()
                                        .on_landmark(tracked, outcome.presence);
                                    tele.faces[0] = outcome.telemetry;
                                    for i in 0..self.extra_count as usize {
                                        tele.faces[1 + i] = self.extra_faces[i];
                                    }
                                    tele.face_count = 1 + self.extra_count;
                                    tele.raw_face_landmarks = outcome.landmarks_img;
                                }
                                None => {
                                    let (faces, count) = faces_from_detections(&dets);
                                    self.extra_faces = [zero_face(); 3];
                                    self.extra_count = 0;
                                    tele.faces = faces;
                                    tele.face_count = count;
                                    self.engine.tracker_mut().on_landmark(roi, 0.0);
                                }
                            }
                        } else {
                            tele.face_count = 0;
                        }
                    }
                }
                Modality::Hand => {
                    let det = self.detect_palm(frame);
                    let roi = det.as_ref().map(hand_roi_from_palm);
                    let score = det.as_ref().map(|p| p.score).unwrap_or(0.0);
                    self.engine.tracker_mut().on_detect(roi, score);
                    if let Some(roi) = roi {
                        let crop_roi = roi.expand(HAND_ROI_EXPAND);
                        match self.landmark_hand(frame, crop_roi) {
                            Some(outcome) => {
                                self.engine.tracker_mut().on_landmark(roi, outcome.confidence);
                                self.last_hand = outcome.landmarks_img;
                                self.last_hand_handedness = outcome.handedness;
                                tele.hand_count = 1;
                                tele.hands[0] = outcome.telemetry;
                            }
                            None => self.engine.tracker_mut().on_landmark(roi, 0.0),
                        }
                    }
                }
                Modality::Idle => {}
            },
            TrackAction::Landmark { roi } => match modality {
                Modality::HeadEye => match self.landmark_face(frame, roi, calibration, timestamp_us) {
                    Some(outcome) => {
                        let tracked = face_roi_from_mesh(&outcome.landmarks_img);
                        self.engine
                            .tracker_mut()
                            .on_landmark(tracked, outcome.presence);
                        tele.faces[0] = outcome.telemetry;
                        for i in 0..self.extra_count as usize {
                            tele.faces[1 + i] = self.extra_faces[i];
                        }
                        tele.face_count = 1 + self.extra_count;
                        tele.raw_face_landmarks = outcome.landmarks_img;
                    }
                    None => {
                        tele.face_count = 0;
                        self.engine.tracker_mut().on_landmark(roi, 0.0);
                    }
                },
                Modality::Hand => match self.landmark_hand(frame, roi) {
                    Some(outcome) => {
                        let tight = Roi {
                            w: roi.w / HAND_ROI_EXPAND,
                            h: roi.h / HAND_ROI_EXPAND,
                            ..roi
                        };
                        self.engine.tracker_mut().on_landmark(tight, outcome.confidence);
                        self.last_hand = outcome.landmarks_img;
                        self.last_hand_handedness = outcome.handedness;
                        tele.hand_count = 1;
                        tele.hands[0] = outcome.telemetry;
                    }
                    None => self.engine.tracker_mut().on_landmark(roi, 0.0),
                },
                _ => {}
            },
        }
        tele
    }
}

/// Crop one ROI into a model input tensor, accumulating the kernel time in `crop_us`.
fn crop_frame(
    frame: &FrameRef,
    roi: &Roi,
    spec: &TensorSpec,
    dst: &mut [f32],
    crop_us: &mut u64,
) -> bool {
    let inv = roi.inverse_affine(spec.width, spec.height);
    let t0 = std::time::Instant::now();
    let ok = frame.crop_affine(&inv, spec, dst).is_ok();
    *crop_us += t0.elapsed().as_micros() as u64;
    ok
}

/// Tight square face ROI for the landmarker crop: side = face box side * `FACE_CROP_SCALE`,
/// pre-divided by the tracker's expansion so the next crop is exactly the scaled box.
pub fn face_roi_from_box(det: &FaceDetection) -> Roi {
    let c = det.center();
    let side = det.width().max(det.height()) * FACE_CROP_SCALE / FACE_ROI_EXPAND;
    Roi::new(c[0], c[1], side, side)
}

/// Tight face ROI derived from the landmark mesh bounding box (indices 0..468).
pub fn face_roi_from_mesh(landmarks_img: &[[f32; 3]; FACE_LANDMARK_COUNT]) -> Roi {
    let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
    let (mut max_x, mut max_y) = (f32::MIN, f32::MIN);
    for lm in landmarks_img.iter().take(468) {
        min_x = min_x.min(lm[0]);
        min_y = min_y.min(lm[1]);
        max_x = max_x.max(lm[0]);
        max_y = max_y.max(lm[1]);
    }
    let side = (max_x - min_x).max(max_y - min_y).max(1.0) * FACE_CROP_SCALE / FACE_ROI_EXPAND;
    Roi::new((min_x + max_x) * 0.5, (min_y + max_y) * 0.5, side, side)
}

/// Rotated hand ROI from the 7 palm keypoints: rotate so the wrist -> middle-finger-base axis
/// points up, shift by `HAND_CROP_SHIFT_Y` and enlarge by `HAND_CROP_SCALE`.
pub fn hand_roi_from_palm(palm: &PalmDetection) -> Roi {
    hand_roi_from_points(palm.keypoints[0], palm.keypoints[2], &palm.keypoints)
}

fn hand_roi_from_points(
    wrist: [f32; 2],
    middle_base: [f32; 2],
    points: &[[f32; 2]],
) -> Roi {
    let dx = middle_base[0] - wrist[0];
    let dy = middle_base[1] - wrist[1];
    let angle = if dx * dx + dy * dy > 1e-6 {
        dx.atan2(-dy)
    } else {
        0.0
    };
    let (s, c) = angle.sin_cos();
    let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
    let (mut max_x, mut max_y) = (f32::MIN, f32::MIN);
    for p in points {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let c0 = [(min_x + max_x) * 0.5, (min_y + max_y) * 0.5];
    let (mut rmin_x, mut rmin_y) = (f32::MAX, f32::MAX);
    let (mut rmax_x, mut rmax_y) = (f32::MIN, f32::MIN);
    for p in points {
        let px = p[0] - c0[0];
        let py = p[1] - c0[1];
        let rx = c * px + s * py;
        let ry = -s * px + c * py;
        rmin_x = rmin_x.min(rx);
        rmin_y = rmin_y.min(ry);
        rmax_x = rmax_x.max(rx);
        rmax_y = rmax_y.max(ry);
    }
    let rw = rmax_x - rmin_x;
    let rh = rmax_y - rmin_y;
    let rcx = (rmin_x + rmax_x) * 0.5;
    let rcy = (rmin_y + rmax_y) * 0.5 + HAND_CROP_SHIFT_Y * rh;
    let side = rw.max(rh).max(1.0) * HAND_CROP_SCALE / HAND_ROI_EXPAND;
    let cx = c0[0] + c * rcx - s * rcy;
    let cy = c0[1] + s * rcx + c * rcy;
    Roi {
        cx,
        cy,
        w: side,
        h: side,
        angle_rad: angle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_roi_is_a_square_scaled_by_the_crop_scale() {
        let det = FaceDetection {
            score: 0.9,
            x1: 100.0,
            y1: 50.0,
            x2: 200.0,
            y2: 200.0,
            keypoints: [[0.0; 2]; 5],
        };
        let roi = face_roi_from_box(&det);
        assert!((roi.cx - 150.0).abs() < 1e-3 && (roi.cy - 125.0).abs() < 1e-3);
        assert!((roi.w - roi.h).abs() < 1e-3);
        assert!((roi.w * FACE_ROI_EXPAND - 150.0 * FACE_CROP_SCALE).abs() < 1e-3);
        assert_eq!(roi.angle_rad, 0.0);
    }

    #[test]
    fn face_roi_from_mesh_tracks_the_landmark_bbox() {
        let mut lm = [[0.0f32; 3]; FACE_LANDMARK_COUNT];
        for (i, p) in lm.iter_mut().enumerate() {
            p[0] = 400.0 + (i % 10) as f32 * 20.0;
            p[1] = 300.0 + (i % 6) as f32 * 30.0;
        }
        let roi = face_roi_from_mesh(&lm);
        assert!((roi.cx - (400.0 + 90.0)).abs() < 1e-3, "cx {}", roi.cx);
        assert!((roi.cy - (300.0 + 75.0)).abs() < 1e-3, "cy {}", roi.cy);
        assert!((roi.w * FACE_ROI_EXPAND - 180.0 * FACE_CROP_SCALE).abs() < 1e-3);
    }

    #[test]
    fn hand_roi_rotates_the_wrist_axis_upwards() {
        // Palm keypoints forming a 100x80 box; wrist at the bottom centre, middle base above it.
        let palm = PalmDetection {
            score: 0.9,
            x1: 100.0,
            y1: 100.0,
            x2: 200.0,
            y2: 180.0,
            keypoints: [
                [150.0, 180.0],
                [120.0, 110.0],
                [150.0, 100.0],
                [180.0, 110.0],
                [190.0, 130.0],
                [130.0, 160.0],
                [170.0, 160.0],
            ],
        };
        let roi = hand_roi_from_palm(&palm);
        // Wrist -> middle base points straight up: angle 0.
        assert!(roi.angle_rad.abs() < 1e-4, "angle {}", roi.angle_rad);
        assert!((roi.w - roi.h).abs() < 1e-4);
        // Keypoints span 70x80: side = 80 * 3.0 / 1.3, centre shifted up by 0.4 * height.
        let expect_side = 80.0 * HAND_CROP_SCALE / HAND_ROI_EXPAND;
        assert!((roi.w - expect_side).abs() < 1e-3, "w {}", roi.w);
        assert!((roi.cy - (140.0 - 0.4 * 80.0)).abs() < 1e-3, "cy {}", roi.cy);

        // Rotate the keypoints 90 degrees: the wrist axis now points to the right (+x), so the
        // crop must rotate by -pi/2 to bring it back upright.
        let mut rotated = palm;
        for kp in rotated.keypoints.iter_mut() {
            let (x, y) = (kp[0] - 150.0, kp[1] - 140.0);
            *kp = [150.0 + y, 140.0 - x];
        }
        let roi2 = hand_roi_from_palm(&rotated);
        assert!((roi2.angle_rad + std::f32::consts::FRAC_PI_2).abs() < 1e-3, "angle {}", roi2.angle_rad);
    }

    #[test]
    fn faces_from_detections_fills_four_slots_best_first() {
        let det = |score: f32| FaceDetection {
            score,
            x1: 0.0,
            y1: 0.0,
            x2: 10.0,
            y2: 10.0,
            keypoints: [[0.0; 2]; 5],
        };
        let (faces, count) = faces_from_detections(&[det(0.9), det(0.7), det(0.6), det(0.55), det(0.5)]);
        assert_eq!(count, 4);
        assert_eq!(faces[0].valid, 1);
        assert!((faces[0].confidence - 0.9).abs() < 1e-6);
        assert!((faces[3].confidence - 0.55).abs() < 1e-6);
        assert_eq!(faces[0].gaze_confidence, 0.0);

        let (none, zero) = faces_from_detections(&[]);
        assert_eq!(zero, 0);
        assert!(none.iter().all(|f| f.valid == 0));
    }

    #[test]
    fn camera_model_uses_the_builtin_camera_offset() {
        let cam = camera_model(1280, 720);
        assert_eq!((cam.width, cam.height), (1280, 720));
        assert!((cam.hfov_deg - CameraModel::DEFAULT_HFOV_DEG).abs() < 1e-6);
        assert!((cam.ipd_mm - CameraModel::DEFAULT_IPD_MM).abs() < 1e-6);
        assert_eq!(
            cam.offset_mm,
            CameraModel::builtin_offset_mm(SCREEN_HEIGHT_MM, BEZEL_INSET_MM)
        );
        assert!(
            cam.offset_mm[1] > 0.0 && cam.offset_mm[1] < SCREEN_HEIGHT_MM * 0.5,
            "the built-in camera sits below the panel top edge: {:?}",
            cam.offset_mm
        );
        let fx = cam.fx();
        assert!(fx.is_finite() && (750.0..850.0).contains(&fx), "fx {fx}");
        assert_eq!(fx, cam.fy());
    }

    #[test]
    fn empty_telemetry_is_zeroed_except_the_timestamp() {
        let t = empty_telemetry(1234);
        assert_eq!(t.timestamp_us, 1234);
        assert_eq!(t.face_count, 0);
        assert_eq!(t.hand_count, 0);
        assert_eq!(t.faces[0].valid, 0);
        assert_eq!(t.hands[0].valid, 0);
    }
}

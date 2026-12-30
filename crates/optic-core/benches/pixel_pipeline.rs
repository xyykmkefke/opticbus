//! Standalone (criterion-free) pixel pipeline benchmark.
//! Run with `cargo bench -p optic-core`.

use optic_core::engine::Roi;
use optic_core::pixel::*;
use std::time::Instant;

const ITERS: usize = 600;
const WARMUP: usize = 60;

fn report(name: &str, mut samples: Vec<f64>) {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = samples.len();
    let mean = samples.iter().sum::<f64>() / n as f64;
    let p50 = samples[n / 2];
    let p99 = samples[(n * 99) / 100];
    let max = samples[n - 1];
    println!("{name:<48} mean {mean:8.1} us | p50 {p50:8.1} us | p99 {p99:8.1} us | max {max:8.1} us");
}

/// Media Foundation buffers are page-aligned and carry tail slack past the last row; model the
/// same layout here so the AVX2 16-byte window loads are exercised.
const SLACK: usize = 64;

fn synthetic_nv12(width: usize, height: usize) -> (Vec<u8>, Vec<u8>) {
    let y: Vec<u8> = (0..width * height + SLACK)
        .map(|i| 16u8.wrapping_add(((i * 7 + (i / width) * 3) % 220) as u8))
        .collect();
    let uv: Vec<u8> = vec![128u8; (width / 2) * (height / 2) * 2 + SLACK];
    (y, uv)
}

fn main() {
    let (w, h) = (1280usize, 720usize);
    let (y, uv) = synthetic_nv12(w, h);
    let frame = Nv12Frame {
        y: &y,
        uv: &uv,
        width: w,
        height: h,
        y_stride: w,
        uv_stride: w,
    };

    let face_roi = Roi::new(640.0, 360.0, 360.0, 360.0);
    let hand_roi = Roi::new(900.0, 400.0, 260.0, 260.0);

    let cases: [(&str, Roi, TensorSpec); 4] = [
        (
            "NV12 720p -> FaceLandmarker 256x256 NHWC RGB",
            face_roi,
            TensorSpec::face_landmarker_256(),
        ),
        (
            "NV12 720p -> YuNet 512x288 NCHW BGR",
            Roi::new(640.0, 360.0, 1280.0, 720.0),
            TensorSpec::yunet_512x288(),
        ),
        (
            "NV12 720p -> Palm 192x192 NHWC RGB",
            hand_roi,
            TensorSpec::palm_192(),
        ),
        (
            "NV12 720p -> Hand 224x224 NHWC RGB",
            hand_roi,
            TensorSpec::hand_224(),
        ),
    ];

    for (name, roi, spec) in cases {
        let mut buf = TensorBuffer::new(spec.len());
        let inv = roi.inverse_affine(spec.width, spec.height);
        for _ in 0..WARMUP {
            crop_affine_nv12(&frame, &inv, &spec, buf.as_mut_slice()).unwrap();
        }
        let mut samples = Vec::with_capacity(ITERS);
        for _ in 0..ITERS {
            let t = Instant::now();
            crop_affine_nv12(&frame, &inv, &spec, buf.as_mut_slice()).unwrap();
            samples.push(t.elapsed().as_secs_f64() * 1e6);
        }
        report(name, samples);
    }

    // YUY2 (packed [Y0, U, Y1, V]) with the same layout slack as the NV12 frame above.
    let yuy2_stride = w * 2 + SLACK;
    let yuy2: Vec<u8> = (0..yuy2_stride * h + SLACK)
        .map(|i| {
            if i >= yuy2_stride * h {
                return 128;
            }
            let col = i % yuy2_stride;
            if col >= w * 2 {
                return 128;
            }
            match col % 4 {
                0 | 2 => 16u8.wrapping_add(((i * 7 + (i / yuy2_stride) * 3) % 220) as u8),
                1 => 128,
                _ => 128,
            }
        })
        .collect();
    let yuy2_frame = Yuy2Frame {
        data: &yuy2,
        width: w,
        height: h,
        stride: yuy2_stride,
    };
    let yuy2_cases: [(&str, Roi, TensorSpec); 4] = [
        (
            "YUY2 720p -> FaceLandmarker 256x256 NHWC RGB",
            face_roi,
            TensorSpec::face_landmarker_256(),
        ),
        (
            "YUY2 720p -> YuNet 512x288 NCHW BGR",
            Roi::new(640.0, 360.0, 1280.0, 720.0),
            TensorSpec::yunet_512x288(),
        ),
        (
            "YUY2 720p -> Palm 192x192 NHWC RGB",
            hand_roi,
            TensorSpec::palm_192(),
        ),
        (
            "YUY2 720p -> Hand 224x224 NHWC RGB",
            hand_roi,
            TensorSpec::hand_224(),
        ),
    ];
    for (name, roi, spec) in yuy2_cases {
        let mut buf = TensorBuffer::new(spec.len());
        let inv = roi.inverse_affine(spec.width, spec.height);
        for _ in 0..WARMUP {
            crop_affine_yuy2(&yuy2_frame, &inv, &spec, buf.as_mut_slice()).unwrap();
        }
        let mut samples = Vec::with_capacity(ITERS);
        for _ in 0..ITERS {
            let t = Instant::now();
            crop_affine_yuy2(&yuy2_frame, &inv, &spec, buf.as_mut_slice()).unwrap();
            samples.push(t.elapsed().as_secs_f64() * 1e6);
        }
        report(name, samples);
    }

    // Tight YUY2 slices (no tail slack) take the scalar fallback by design.
    let yuy2_tight = Yuy2Frame {
        data: &yuy2[..(h - 1) * yuy2_stride + w * 2],
        width: w,
        height: h,
        stride: yuy2_stride,
    };
    let yuy2_scalar_cases: [(&str, Roi, TensorSpec); 4] = [
        (
            "YUY2 720p -> FaceLandmarker (tight, scalar)",
            face_roi,
            TensorSpec::face_landmarker_256(),
        ),
        (
            "YUY2 720p -> YuNet 512x288 (tight, scalar)",
            Roi::new(640.0, 360.0, 1280.0, 720.0),
            TensorSpec::yunet_512x288(),
        ),
        (
            "YUY2 720p -> Palm 192x192 (tight, scalar)",
            hand_roi,
            TensorSpec::palm_192(),
        ),
        (
            "YUY2 720p -> Hand 224x224 (tight, scalar)",
            hand_roi,
            TensorSpec::hand_224(),
        ),
    ];
    for (name, roi, spec) in yuy2_scalar_cases {
        let inv = roi.inverse_affine(spec.width, spec.height);
        let mut buf = TensorBuffer::new(spec.len());
        for _ in 0..WARMUP {
            crop_affine_yuy2(&yuy2_tight, &inv, &spec, buf.as_mut_slice()).unwrap();
        }
        let mut samples = Vec::with_capacity(ITERS);
        for _ in 0..ITERS {
            let t = Instant::now();
            crop_affine_yuy2(&yuy2_tight, &inv, &spec, buf.as_mut_slice()).unwrap();
            samples.push(t.elapsed().as_secs_f64() * 1e6);
        }
        report(name, samples);
    }

    // Full-frame 720p identity NV12 -> NV12-sized RGB tensor (worst-case scalar loop).
    let mut big = TensorBuffer::new(w * h * 3);
    let spec = TensorSpec {
        width: w,
        height: h,
        layout: TensorLayout::Nchw,
        order: ColorOrder::Rgb,
        unit_range: true,
    };
    for _ in 0..5 {
        crop_affine_nv12(&frame, &Affine2x3::IDENTITY, &spec, big.as_mut_slice()).unwrap();
    }
    let mut samples = Vec::with_capacity(30);
    for _ in 0..30 {
        let t = Instant::now();
        crop_affine_nv12(&frame, &Affine2x3::IDENTITY, &spec, big.as_mut_slice()).unwrap();
        samples.push(t.elapsed().as_secs_f64() * 1e6);
    }
    report("NV12 720p -> 1280x720 NCHW RGB (full frame)", samples);

    // Tight slices (no tail slack) take the scalar fallback by design.
    let y_tight = &y[..w * h];
    let uv_tight = &uv[..(w / 2) * (h / 2) * 2];
    let tight = Nv12Frame {
        y: y_tight,
        uv: uv_tight,
        width: w,
        height: h,
        y_stride: w,
        uv_stride: w,
    };
    let spec = TensorSpec::face_landmarker_256();
    let inv = face_roi.inverse_affine(spec.width, spec.height);
    let mut buf = TensorBuffer::new(spec.len());
    for _ in 0..WARMUP {
        crop_affine_nv12(&tight, &inv, &spec, buf.as_mut_slice()).unwrap();
    }
    let mut samples = Vec::with_capacity(ITERS);
    for _ in 0..ITERS {
        let t = Instant::now();
        crop_affine_nv12(&tight, &inv, &spec, buf.as_mut_slice()).unwrap();
        samples.push(t.elapsed().as_secs_f64() * 1e6);
    }
    report("NV12 720p -> FaceLandmarker (tight slice, scalar)", samples);
}

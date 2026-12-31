//! Zero-allocation NV12 / YUY2 -> NCHW / NHWC affine crop with BT.601 colour conversion.

use std::alloc::{alloc, dealloc, Layout};
use std::ptr::NonNull;

pub const TENSOR_ALIGN: usize = 64;

/// 64-byte aligned `f32` buffer reused across frames.
pub struct TensorBuffer {
    ptr: NonNull<f32>,
    len: usize,
    layout: Layout,
}

impl TensorBuffer {
    pub fn new(len: usize) -> Self {
        assert!(len > 0, "tensor buffer must be non-empty");
        let layout = Layout::from_size_align(len * core::mem::size_of::<f32>(), TENSOR_ALIGN)
            .expect("valid tensor layout");
        // SAFETY: layout has non-zero size.
        let raw = unsafe { alloc(layout) };
        let ptr = NonNull::new(raw as *mut f32).expect("tensor allocation failed");
        Self { ptr, len, layout }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[f32] {
        // SAFETY: allocation is valid for `len` f32 and initialized by the crop routine before reads.
        unsafe { core::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [f32] {
        // SAFETY: exclusive access, allocation valid for `len` f32.
        unsafe { core::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }

    pub fn as_ptr(&self) -> *const f32 {
        self.ptr.as_ptr()
    }
}

impl Drop for TensorBuffer {
    fn drop(&mut self) {
        // SAFETY: same layout used for allocation.
        unsafe { dealloc(self.ptr.as_ptr() as *mut u8, self.layout) }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Nv12Frame<'a> {
    pub y: &'a [u8],
    pub uv: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub y_stride: usize,
    pub uv_stride: usize,
}

#[derive(Copy, Clone, Debug)]
pub struct Yuy2Frame<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub stride: usize,
}

/// A camera frame in either pixel format the host negotiates.
#[derive(Copy, Clone, Debug)]
pub enum FrameRef<'a> {
    Nv12(Nv12Frame<'a>),
    Yuy2(Yuy2Frame<'a>),
}

impl<'a> FrameRef<'a> {
    pub fn width(&self) -> usize {
        match self {
            FrameRef::Nv12(f) => f.width,
            FrameRef::Yuy2(f) => f.width,
        }
    }

    pub fn height(&self) -> usize {
        match self {
            FrameRef::Nv12(f) => f.height,
            FrameRef::Yuy2(f) => f.height,
        }
    }

    /// Luma of image pixel `(u, v)` in `[0, 255]` (NV12 Y plane / YUY2 even byte); out-of-range
    /// indices return 0. Used by the classical iris detector on the full-resolution frame.
    #[inline]
    pub fn luma_at(&self, u: usize, v: usize) -> f32 {
        match self {
            FrameRef::Nv12(f) => f
                .y
                .get(v * f.y_stride + u)
                .copied()
                .unwrap_or(0) as f32,
            FrameRef::Yuy2(f) => f
                .data
                .get(v * f.stride + 2 * u)
                .copied()
                .unwrap_or(0) as f32,
        }
    }

    /// Crop + scale + colour-convert into `dst` with the kernel for this pixel format.
    pub fn crop_affine(
        &self,
        inv: &Affine2x3,
        spec: &TensorSpec,
        dst: &mut [f32],
    ) -> Result<(), PixelError> {
        match self {
            FrameRef::Nv12(f) => crop_affine_nv12(f, inv, spec, dst),
            FrameRef::Yuy2(f) => crop_affine_yuy2(f, inv, spec, dst),
        }
    }
}

/// Maps destination pixel index `(x, y)` to source pixel index `(u, v)`:
/// `u = m0*x + m1*y + m2`, `v = m3*x + m4*y + m5`. Integer coordinates are pixel centres.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Affine2x3 {
    pub m: [f32; 6],
}

impl Affine2x3 {
    pub const IDENTITY: Self = Self {
        m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    };

    pub fn map(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.m[0] * x + self.m[1] * y + self.m[2],
            self.m[3] * x + self.m[4] * y + self.m[5],
        )
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TensorLayout {
    Nchw,
    Nhwc,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColorOrder {
    Rgb,
    Bgr,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TensorSpec {
    pub width: usize,
    pub height: usize,
    pub layout: TensorLayout,
    pub order: ColorOrder,
    /// `true` -> `[0.0, 1.0]`; `false` -> `[0.0, 255.0]`.
    pub unit_range: bool,
}

impl TensorSpec {
    pub const fn len(&self) -> usize {
        self.width * self.height * 3
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// YuNet face detector: BGR, `[0, 255]`, `[1, 3, 288, 512]` (16:9, both dims divisible by 32).
    pub const fn yunet_512x288() -> Self {
        Self {
            width: 512,
            height: 288,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Bgr,
            unit_range: false,
        }
    }

    /// Face Landmarker: RGB, `[0, 1]`, `[1, 256, 256, 3]` (NHWC, as the ONNX input expects).
    pub const fn face_landmarker_256() -> Self {
        Self {
            width: 256,
            height: 256,
            layout: TensorLayout::Nhwc,
            order: ColorOrder::Rgb,
            unit_range: true,
        }
    }

    /// FaceMesh 192 (`OPTIC_FACE_MODEL=mesh192`): RGB, `[0, 1]`, `[1, 3, 192, 192]` (NCHW).
    pub const fn face_mesh_192() -> Self {
        Self {
            width: 192,
            height: 192,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: true,
        }
    }

    /// Palm detector: RGB, `[0, 1]`, `[1, 192, 192, 3]` (NHWC).
    pub const fn palm_192() -> Self {
        Self {
            width: 192,
            height: 192,
            layout: TensorLayout::Nhwc,
            order: ColorOrder::Rgb,
            unit_range: true,
        }
    }

    /// Hand landmarker: RGB, `[0, 1]`, `[1, 224, 224, 3]` (NHWC).
    pub const fn hand_224() -> Self {
        Self {
            width: 224,
            height: 224,
            layout: TensorLayout::Nhwc,
            order: ColorOrder::Rgb,
            unit_range: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PixelError {
    InvalidFrame,
    OddDimensions,
    DestinationTooSmall { need: usize, got: usize },
    NonFiniteAffine,
}

impl core::fmt::Display for PixelError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PixelError::InvalidFrame => write!(f, "frame slices are smaller than stride/dimensions"),
            PixelError::OddDimensions => write!(f, "YUV 4:2:0 frames need even width and height"),
            PixelError::DestinationTooSmall { need, got } => {
                write!(f, "destination tensor needs {need} floats, got {got}")
            }
            PixelError::NonFiniteAffine => write!(f, "affine matrix contains non-finite values"),
        }
    }
}

impl std::error::Error for PixelError {}

/// BT.601 limited range YUV -> RGB in `[0, 255]`.
#[inline(always)]
fn yuv_to_rgb(y: f32, cb: f32, cr: f32) -> [f32; 3] {
    let yf = (y - 16.0) * (255.0 / 219.0);
    let u = (cb - 128.0) * (255.0 / 224.0);
    let v = (cr - 128.0) * (255.0 / 224.0);
    let r = yf + 1.402 * v;
    let g = yf - 0.344_136 * u - 0.714_136 * v;
    let b = yf + 1.772 * u;
    [r.clamp(0.0, 255.0), g.clamp(0.0, 255.0), b.clamp(0.0, 255.0)]
}

#[inline(always)]
fn fixed16(v: f32, max: f32) -> i64 {
    ((v.min(max).max(0.0)) * 65536.0) as i64
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn write_rgb(
    dst: &mut [f32],
    nchw: bool,
    bgr: bool,
    scale: f32,
    plane: usize,
    dst_w: usize,
    x: usize,
    y: usize,
    rgb: [f32; 3],
) {
    let (r, g, b) = if bgr {
        (rgb[2] * scale, rgb[1] * scale, rgb[0] * scale)
    } else {
        (rgb[0] * scale, rgb[1] * scale, rgb[2] * scale)
    };
    let idx = y * dst_w + x;
    // SAFETY: `validate_dst` guarantees `dst.len() >= 3 * plane` and `idx < plane`.
    unsafe {
        if nchw {
            *dst.get_unchecked_mut(idx) = r;
            *dst.get_unchecked_mut(plane + idx) = g;
            *dst.get_unchecked_mut(2 * plane + idx) = b;
        } else {
            let o = idx * 3;
            *dst.get_unchecked_mut(o) = r;
            *dst.get_unchecked_mut(o + 1) = g;
            *dst.get_unchecked_mut(o + 2) = b;
        }
    }
}

/// Bilinear NV12 sample at fixed-point coordinate `uc` (16.16) for one destination pixel.
/// `uc` must already be clamped to `[0, (width - 1) << 16]`; row offsets and weights come
/// from the destination row.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn nv12_sample(
    y_ptr: *const u8,
    uv_ptr: *const u8,
    w: usize,
    cw: usize,
    yr0: usize,
    yr1: usize,
    cr0: usize,
    cr1: usize,
    ify: i32,
    fy_i: i32,
    icfy: i32,
    cfy_i: i32,
    uc: i32,
) -> (f32, f32, f32) {
    let x0 = (uc >> 16) as usize;
    let x1 = (x0 + 1).min(w - 1);
    let fx_i = (uc >> 8) & 0xFF;
    let ifx = 256 - fx_i;

    // SAFETY: `x0 < w`, `x1 < w`, rows fit inside the validated Y plane.
    // Bilinear sums stay below 2^31 (255 * 256 * 256 * 2 < 2^25).
    let y00 = *y_ptr.add(yr0 + x0) as i32;
    let y01 = *y_ptr.add(yr0 + x1) as i32;
    let y10 = *y_ptr.add(yr1 + x0) as i32;
    let y11 = *y_ptr.add(yr1 + x1) as i32;
    let y_top = y00 * ifx + y01 * fx_i;
    let y_bot = y10 * ifx + y11 * fx_i;
    let yv = ((y_top * ify + y_bot * fy_i) >> 16) as f32;

    let cuf = (uc >> 1).min(((cw as i32) - 1) << 16);
    let cx0 = (cuf >> 16) as usize;
    let cx1 = (cx0 + 1).min(cw - 1);
    let cfx_i = (cuf >> 8) & 0xFF;
    let icfx = 256 - cfx_i;
    let c00 = cr0 + cx0 * 2;
    let c01 = cr0 + cx1 * 2;
    let c10 = cr1 + cx0 * 2;
    let c11 = cr1 + cx1 * 2;
    let cb_top = *uv_ptr.add(c00) as i32 * icfx + *uv_ptr.add(c01) as i32 * cfx_i;
    let cb_bot = *uv_ptr.add(c10) as i32 * icfx + *uv_ptr.add(c11) as i32 * cfx_i;
    let cb = ((cb_top * icfy + cb_bot * cfy_i) >> 16) as f32;
    let cr_top = *uv_ptr.add(c00 + 1) as i32 * icfx + *uv_ptr.add(c01 + 1) as i32 * cfx_i;
    let cr_bot = *uv_ptr.add(c10 + 1) as i32 * icfx + *uv_ptr.add(c11 + 1) as i32 * cfx_i;
    let cr = ((cr_top * icfy + cr_bot * cfy_i) >> 16) as f32;
    (yv, cb, cr)
}

fn validate_nv12(frame: &Nv12Frame) -> Result<(), PixelError> {
    if frame.width < 2 || frame.height < 2 {
        return Err(PixelError::InvalidFrame);
    }
    if !frame.width.is_multiple_of(2) || !frame.height.is_multiple_of(2) {
        return Err(PixelError::OddDimensions);
    }
    let y_need = (frame.height - 1) * frame.y_stride + frame.width;
    let uv_need = (frame.height / 2 - 1) * frame.uv_stride + frame.width;
    if frame.y.len() < y_need || frame.uv.len() < uv_need {
        return Err(PixelError::InvalidFrame);
    }
    Ok(())
}

fn validate_yuy2(frame: &Yuy2Frame) -> Result<(), PixelError> {
    if frame.width < 2 || frame.height < 2 {
        return Err(PixelError::InvalidFrame);
    }
    if !frame.width.is_multiple_of(2) {
        return Err(PixelError::OddDimensions);
    }
    let need = (frame.height - 1) * frame.stride + frame.width * 2;
    if frame.data.len() < need {
        return Err(PixelError::InvalidFrame);
    }
    Ok(())
}

fn validate_dst(spec: &TensorSpec, dst: &[f32]) -> Result<(), PixelError> {
    let need = spec.len();
    if dst.len() < need {
        return Err(PixelError::DestinationTooSmall {
            need,
            got: dst.len(),
        });
    }
    Ok(())
}

fn validate_affine(inv: &Affine2x3) -> Result<(), PixelError> {
    if inv.m.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(PixelError::NonFiniteAffine)
    }
}

/// Crop + scale + colour-convert an NV12 frame into a model input tensor in one pass.
///
/// Source coordinates are tracked in 16.16 fixed point and the bilinear weights in 8-bit
/// fixed point, so the inner loop has no float->int conversions and no branches on data.
/// On x86_64 with AVX2 this dispatches to an 8-pixel vector kernel that produces the same
/// bits as the scalar loop; see `crop_affine_nv12_avx2` for its preconditions.
pub fn crop_affine_nv12(
    frame: &Nv12Frame,
    inv: &Affine2x3,
    spec: &TensorSpec,
    dst: &mut [f32],
) -> Result<(), PixelError> {
    validate_nv12(frame)?;
    validate_dst(spec, dst)?;
    validate_affine(inv)?;

    #[cfg(target_arch = "x86_64")]
    {
        let w = frame.width;
        let h = frame.height;
        let du = (inv.m[0] * 65536.0) as i64;
        let y_need = (h - 1) * frame.y_stride + w + 15;
        let uv_need = (h / 2 - 1) * frame.uv_stride + w + 14;
        if spec.width >= 8
            && inv.m[0] >= 0.0
            && du <= 262_144
            && frame.y.len() >= y_need
            && frame.uv.len() >= uv_need
            && std::arch::is_x86_feature_detected!("avx2")
        {
            // SAFETY: AVX2 is available at runtime, all slices were validated above, and the
            // step/slack bounds checked here are the invariants the kernel relies on.
            unsafe { crop_affine_nv12_avx2(frame, inv, spec, dst) };
            return Ok(());
        }
    }

    crop_affine_nv12_scalar(frame, inv, spec, dst);
    Ok(())
}

fn crop_affine_nv12_scalar(
    frame: &Nv12Frame,
    inv: &Affine2x3,
    spec: &TensorSpec,
    dst: &mut [f32],
) {
    let m = inv.m;
    let w = frame.width;
    let h = frame.height;
    let cw = w / 2;
    let ch = h / 2;
    let max_u = (w - 1) as f32;
    let max_v = (h - 1) as f32;
    let y_ptr = frame.y.as_ptr();
    let uv_ptr = frame.uv.as_ptr();

    let nchw = spec.layout == TensorLayout::Nchw;
    let bgr = spec.order == ColorOrder::Bgr;
    let scale = if spec.unit_range { 1.0 / 255.0 } else { 1.0 };
    let plane = spec.width * spec.height;
    let dst_w = spec.width;

    let du_fixed = (m[0] * 65536.0) as i64;

    for y in 0..spec.height {
        let yf = y as f32;
        let vf = fixed16(m[4] * yf + m[5], max_v);
        let y0 = (vf >> 16) as usize;
        let y1 = (y0 + 1).min(h - 1);
        let fy_i = ((vf >> 8) & 0xFF) as i32;
        let ify = 256 - fy_i;

        let cvf = (vf >> 1).min((ch as i64 - 1) << 16);
        let cy0 = (cvf >> 16) as usize;
        let cy1 = (cy0 + 1).min(ch - 1);
        let cfy_i = ((cvf >> 8) & 0xFF) as i32;
        let icfy = 256 - cfy_i;

        let yr0 = y0 * frame.y_stride;
        let yr1 = y1 * frame.y_stride;
        let cr0 = cy0 * frame.uv_stride;
        let cr1 = cy1 * frame.uv_stride;

        let mut uf = fixed16(m[1] * yf + m[2], max_u);

        for x in 0..spec.width {
            let uc = uf.max(0).min((w as i64 - 1) << 16) as i32;
            // SAFETY: `uc` is clamped to the frame width; rows fit the validated planes.
            let (yv, cb, cr) = unsafe {
                nv12_sample(
                    y_ptr, uv_ptr, w, cw, yr0, yr1, cr0, cr1, ify, fy_i, icfy, cfy_i, uc,
                )
            };
            write_rgb(
                dst,
                nchw,
                bgr,
                scale,
                plane,
                dst_w,
                x,
                y,
                yuv_to_rgb(yv, cb, cr),
            );
            uf += du_fixed;
        }
    }
}

/// AVX2 NV12 crop for NCHW and NHWC destinations: eight destination pixels per iteration.
///
/// Each chunk samples four source bytes per pixel with two 16-byte loads per row and a
/// `vpshufb` whose mask is built from the per-lane source offsets, so the inner loop has no
/// scalar loads, no gathers and no branches on data. The integer bilinear and `f32` BT.601
/// math is identical to the scalar reference, so both paths are bit-for-bit equal.
///
/// The dispatcher only selects this path when `m[0] >= 0` (monotone x), `m[0] <= 4.0` (every
/// chunk stays inside a 16-byte source window) and both planes have the tail slack the
/// 16-byte loads need; everything else falls back to the scalar kernel.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn crop_affine_nv12_avx2(
    frame: &Nv12Frame,
    inv: &Affine2x3,
    spec: &TensorSpec,
    dst: &mut [f32],
) {
    use core::arch::x86_64::*;

    let m = inv.m;
    let w = frame.width;
    let h = frame.height;
    let cw = w / 2;
    let ch = h / 2;
    let max_u = (w - 1) as f32;
    let max_v = (h - 1) as f32;
    let y_ptr = frame.y.as_ptr();
    let uv_ptr = frame.uv.as_ptr();

    let nchw = spec.layout == TensorLayout::Nchw;
    let bgr = spec.order == ColorOrder::Bgr;
    let scale = if spec.unit_range { 1.0 / 255.0 } else { 1.0 };
    let plane = spec.width * spec.height;
    let dst_w = spec.width;
    let du_fixed = (m[0] * 65536.0) as i64;
    let max_uc = ((w as i64 - 1) << 16) as i32;
    let max_cuf = (((cw as i64) - 1) << 16) as i32;

    let v_255 = _mm256_set1_ps(255.0);
    let v_zero = _mm256_setzero_ps();
    let v_16 = _mm256_set1_ps(16.0);
    let v_128 = _mm256_set1_ps(128.0);
    let v_yk = _mm256_set1_ps(255.0 / 219.0);
    let v_ck = _mm256_set1_ps(255.0 / 224.0);
    let v_rv = _mm256_set1_ps(1.402);
    let v_gu = _mm256_set1_ps(0.344_136);
    let v_gv = _mm256_set1_ps(0.714_136);
    let v_bu = _mm256_set1_ps(1.772);
    let v_scale = _mm256_set1_ps(scale);
    let v_256 = _mm256_set1_epi32(256);
    let v_ff = _mm256_set1_epi32(0xFF);
    let v_ffff = _mm256_set1_epi32(0xFFFF);
    let v_zero_i = _mm256_setzero_si256();
    let v_max_uc = _mm256_set1_epi32(max_uc);
    let v_max_cuf = _mm256_set1_epi32(max_cuf);
    let v_max_x = _mm256_set1_epi32(w as i32 - 1);
    let v_max_cx = _mm256_set1_epi32(cw as i32 - 1);
    let v_lane = _mm256_setr_epi32(0, 0, 0, 0, 4, 4, 4, 4);
    let v_k = _mm256_mullo_epi32(
        _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7),
        _mm256_set1_epi32(du_fixed as i32),
    );
    let v_du8 = _mm256_set1_epi32((du_fixed * 8) as i32);
    let v_y_mul = _mm256_set1_epi32(0x0101);
    let v_y_add = _mm256_set1_epi32(0x0100);
    let v_c_mul = _mm256_set1_epi32(0x0202_0202);
    let v_c_add = _mm256_set1_epi32(0x0302_0100);
    let v_rep16 = _mm256_set1_epi32(0x0001_0001);

    let dst_ptr = dst.as_mut_ptr();
    let chunks = spec.width / 8;

    for y in 0..spec.height {
        let yf = y as f32;
        let vf = fixed16(m[4] * yf + m[5], max_v);
        let y0 = (vf >> 16) as usize;
        let y1 = (y0 + 1).min(h - 1);
        let fy_i = ((vf >> 8) & 0xFF) as i32;
        let ify = 256 - fy_i;

        let cvf = (vf >> 1).min((ch as i64 - 1) << 16);
        let cy0 = (cvf >> 16) as usize;
        let cy1 = (cy0 + 1).min(ch - 1);
        let cfy_i = ((cvf >> 8) & 0xFF) as i32;
        let icfy = 256 - cfy_i;

        let yr0 = y0 * frame.y_stride;
        let yr1 = y1 * frame.y_stride;
        let cr0 = cy0 * frame.uv_stride;
        let cr1 = cy1 * frame.uv_stride;

        let v_ify = _mm256_set1_epi32(ify);
        let v_fy = _mm256_set1_epi32(fy_i);
        let v_icfy = _mm256_set1_epi32(icfy);
        let v_cfy = _mm256_set1_epi32(cfy_i);

        let uf_base = fixed16(m[1] * yf + m[2], max_u);
        let uf_end = uf_base + ((dst_w - 1) as i64) * du_fixed;
        let row_off = y * dst_w;

        if uf_base.abs() >= (1 << 30) || uf_end.abs() >= (1 << 30) {
            // Extreme affine offsets do not fit the i32 lane stepping: scalar row.
            let mut uf = uf_base;
            for x in 0..spec.width {
                let uc = uf.max(0).min(max_uc as i64) as i32;
                // SAFETY: `uc` is clamped to the frame width; rows fit the validated planes.
                let (yv, cb, cr) = nv12_sample(
                    y_ptr, uv_ptr, w, cw, yr0, yr1, cr0, cr1, ify, fy_i, icfy, cfy_i, uc,
                );
                write_rgb(
                    dst,
                    nchw,
                    bgr,
                    scale,
                    plane,
                    dst_w,
                    x,
                    y,
                    yuv_to_rgb(yv, cb, cr),
                );
                uf += du_fixed;
            }
            continue;
        }

        let mut v_uf = _mm256_set1_epi32(uf_base as i32);

        for c in 0..chunks {
            let x = c * 8;
            let t = _mm256_add_epi32(v_uf, v_k);
            v_uf = _mm256_add_epi32(v_uf, v_du8);
            let uc = _mm256_min_epi32(_mm256_max_epi32(t, v_zero_i), v_max_uc);

            let x0 = _mm256_srli_epi32(uc, 16);
            let fx = _mm256_and_si256(_mm256_srli_epi32(uc, 8), v_ff);
            let ifx = _mm256_sub_epi32(v_256, fx);
            let m_last = _mm256_cmpeq_epi32(x0, v_max_x);

            let cuf = _mm256_min_epi32(_mm256_srli_epi32(uc, 1), v_max_cuf);
            let cx0 = _mm256_srli_epi32(cuf, 16);
            let cfx = _mm256_and_si256(_mm256_srli_epi32(cuf, 8), v_ff);
            let icfx = _mm256_sub_epi32(v_256, cfx);
            let m_last_c = _mm256_cmpeq_epi32(cx0, v_max_cx);

            // Byte-granular shuffle masks: luma reads bytes [d, d+1] of its 16-byte window,
            // chroma reads the full (Cb, Cr) pair for both taps at [2d, 2d+1, 2d+2, 2d+3].
            let x_base = _mm256_permutevar8x32_epi32(x0, v_lane);
            let mask_y = _mm256_add_epi32(
                _mm256_mullo_epi32(_mm256_sub_epi32(x0, x_base), v_y_mul),
                v_y_add,
            );
            let c_base = _mm256_permutevar8x32_epi32(cx0, v_lane);
            let mask_c = _mm256_add_epi32(
                _mm256_mullo_epi32(_mm256_sub_epi32(cx0, c_base), v_c_mul),
                v_c_add,
            );

            let x_lo = _mm_cvtsi128_si32(_mm256_castsi256_si128(x0)) as usize;
            let x_hi = _mm_cvtsi128_si32(_mm256_extracti128_si256(x0, 1)) as usize;
            let cx_lo = _mm_cvtsi128_si32(_mm256_castsi256_si128(cx0)) as usize;
            let cx_hi = _mm_cvtsi128_si32(_mm256_extracti128_si256(cx0, 1)) as usize;

            // SAFETY: the dispatcher guarantees 15 bytes of luma and 14 bytes of chroma slack
            // past the last sampled row, so each 16-byte window load stays inside the slice.
            let s0 = _mm256_inserti128_si256(
                _mm256_castsi128_si256(_mm_loadu_si128(y_ptr.add(yr0 + x_lo) as *const __m128i)),
                _mm_loadu_si128(y_ptr.add(yr0 + x_hi) as *const __m128i),
                1,
            );
            let s1 = _mm256_inserti128_si256(
                _mm256_castsi128_si256(_mm_loadu_si128(y_ptr.add(yr1 + x_lo) as *const __m128i)),
                _mm_loadu_si128(y_ptr.add(yr1 + x_hi) as *const __m128i),
                1,
            );
            let w0 = _mm256_shuffle_epi8(s0, mask_y);
            let w1 = _mm256_shuffle_epi8(s1, mask_y);
            let y00 = _mm256_and_si256(w0, v_ff);
            let y01 = _mm256_and_si256(_mm256_srli_epi32(w0, 8), v_ff);
            let y10 = _mm256_and_si256(w1, v_ff);
            let y11 = _mm256_and_si256(_mm256_srli_epi32(w1, 8), v_ff);
            let y01 = _mm256_blendv_epi8(y01, y00, m_last);
            let y11 = _mm256_blendv_epi8(y11, y10, m_last);

            let q0 = _mm256_shuffle_epi8(
                _mm256_inserti128_si256(
                    _mm256_castsi128_si256(
                        _mm_loadu_si128(uv_ptr.add(cr0 + cx_lo * 2) as *const __m128i),
                    ),
                    _mm_loadu_si128(uv_ptr.add(cr0 + cx_hi * 2) as *const __m128i),
                    1,
                ),
                mask_c,
            );
            let q1 = _mm256_shuffle_epi8(
                _mm256_inserti128_si256(
                    _mm256_castsi128_si256(
                        _mm_loadu_si128(uv_ptr.add(cr1 + cx_lo * 2) as *const __m128i),
                    ),
                    _mm_loadu_si128(uv_ptr.add(cr1 + cx_hi * 2) as *const __m128i),
                    1,
                ),
                mask_c,
            );
            let q0 = _mm256_blendv_epi8(
                q0,
                _mm256_mullo_epi32(_mm256_and_si256(q0, v_ffff), v_rep16),
                m_last_c,
            );
            let q1 = _mm256_blendv_epi8(
                q1,
                _mm256_mullo_epi32(_mm256_and_si256(q1, v_ffff), v_rep16),
                m_last_c,
            );

            let cb00 = _mm256_and_si256(q0, v_ff);
            let cr00 = _mm256_and_si256(_mm256_srli_epi32(q0, 8), v_ff);
            let cb01 = _mm256_and_si256(_mm256_srli_epi32(q0, 16), v_ff);
            let cr01 = _mm256_srli_epi32(q0, 24);
            let cb10 = _mm256_and_si256(q1, v_ff);
            let cr10 = _mm256_and_si256(_mm256_srli_epi32(q1, 8), v_ff);
            let cb11 = _mm256_and_si256(_mm256_srli_epi32(q1, 16), v_ff);
            let cr11 = _mm256_srli_epi32(q1, 24);

            let y_top = _mm256_add_epi32(_mm256_mullo_epi32(y00, ifx), _mm256_mullo_epi32(y01, fx));
            let y_bot = _mm256_add_epi32(_mm256_mullo_epi32(y10, ifx), _mm256_mullo_epi32(y11, fx));
            let yv_i = _mm256_srai_epi32(
                _mm256_add_epi32(
                    _mm256_mullo_epi32(y_top, v_ify),
                    _mm256_mullo_epi32(y_bot, v_fy),
                ),
                16,
            );
            let yv = _mm256_cvtepi32_ps(yv_i);

            let cb_top =
                _mm256_add_epi32(_mm256_mullo_epi32(cb00, icfx), _mm256_mullo_epi32(cb01, cfx));
            let cb_bot =
                _mm256_add_epi32(_mm256_mullo_epi32(cb10, icfx), _mm256_mullo_epi32(cb11, cfx));
            let cb_i = _mm256_srai_epi32(
                _mm256_add_epi32(
                    _mm256_mullo_epi32(cb_top, v_icfy),
                    _mm256_mullo_epi32(cb_bot, v_cfy),
                ),
                16,
            );
            let cb = _mm256_cvtepi32_ps(cb_i);

            let cr_top =
                _mm256_add_epi32(_mm256_mullo_epi32(cr00, icfx), _mm256_mullo_epi32(cr01, cfx));
            let cr_bot =
                _mm256_add_epi32(_mm256_mullo_epi32(cr10, icfx), _mm256_mullo_epi32(cr11, cfx));
            let cr_i = _mm256_srai_epi32(
                _mm256_add_epi32(
                    _mm256_mullo_epi32(cr_top, v_icfy),
                    _mm256_mullo_epi32(cr_bot, v_cfy),
                ),
                16,
            );
            let cr = _mm256_cvtepi32_ps(cr_i);

            let yf_v = _mm256_mul_ps(_mm256_sub_ps(yv, v_16), v_yk);
            let u_v = _mm256_mul_ps(_mm256_sub_ps(cb, v_128), v_ck);
            let v_v = _mm256_mul_ps(_mm256_sub_ps(cr, v_128), v_ck);

            let mut r = _mm256_add_ps(yf_v, _mm256_mul_ps(v_rv, v_v));
            let g = _mm256_sub_ps(
                _mm256_sub_ps(yf_v, _mm256_mul_ps(v_gu, u_v)),
                _mm256_mul_ps(v_gv, v_v),
            );
            let mut b = _mm256_add_ps(yf_v, _mm256_mul_ps(v_bu, u_v));

            r = _mm256_mul_ps(_mm256_max_ps(_mm256_min_ps(r, v_255), v_zero), v_scale);
            let g = _mm256_mul_ps(_mm256_max_ps(_mm256_min_ps(g, v_255), v_zero), v_scale);
            b = _mm256_mul_ps(_mm256_max_ps(_mm256_min_ps(b, v_255), v_zero), v_scale);

            if bgr {
                core::mem::swap(&mut r, &mut b);
            }

            let idx = row_off + x;
            if nchw {
                _mm256_storeu_ps(dst_ptr.add(idx), r);
                _mm256_storeu_ps(dst_ptr.add(plane + idx), g);
                _mm256_storeu_ps(dst_ptr.add(2 * plane + idx), b);
            } else {
                // NHWC: interleave the three 8-lane vectors into 24 contiguous floats.
                let mut rr = [0.0f32; 8];
                let mut gg = [0.0f32; 8];
                let mut bb = [0.0f32; 8];
                _mm256_storeu_ps(rr.as_mut_ptr(), r);
                _mm256_storeu_ps(gg.as_mut_ptr(), g);
                _mm256_storeu_ps(bb.as_mut_ptr(), b);
                let o = idx * 3;
                for i in 0..8 {
                    *dst_ptr.add(o + i * 3) = rr[i];
                    *dst_ptr.add(o + i * 3 + 1) = gg[i];
                    *dst_ptr.add(o + i * 3 + 2) = bb[i];
                }
            }
        }

        let tail = chunks * 8;
        for x in tail..spec.width {
            let uf = uf_base + (x as i64) * du_fixed;
            let uc = uf.max(0).min(max_uc as i64) as i32;
            // SAFETY: `uc` is clamped to the frame width; rows fit the validated planes.
            let (yv, cb, cr) = nv12_sample(
                y_ptr, uv_ptr, w, cw, yr0, yr1, cr0, cr1, ify, fy_i, icfy, cfy_i, uc,
            );
            write_rgb(
                dst,
                nchw,
                bgr,
                scale,
                plane,
                dst_w,
                x,
                y,
                yuv_to_rgb(yv, cb, cr),
            );
        }
    }
}

/// Crop + scale + colour-convert a packed YUY2 frame into a model input tensor in one pass.
///
/// On x86_64 with AVX2 this dispatches to an 8-pixel vector kernel that produces the same bits
/// as the scalar loop; see `crop_affine_yuy2_avx2` for its preconditions.
pub fn crop_affine_yuy2(
    frame: &Yuy2Frame,
    inv: &Affine2x3,
    spec: &TensorSpec,
    dst: &mut [f32],
) -> Result<(), PixelError> {
    validate_yuy2(frame)?;
    validate_dst(spec, dst)?;
    validate_affine(inv)?;

    #[cfg(target_arch = "x86_64")]
    {
        if yuy2_avx2_eligible(frame, inv, spec) {
            // SAFETY: AVX2 is available at runtime, all slices were validated above, and the
            // step/slack/range bounds checked here are the invariants the kernel relies on.
            unsafe { crop_affine_yuy2_avx2(frame, inv, spec, dst) };
            return Ok(());
        }
    }

    crop_affine_yuy2_scalar(frame, inv, spec, dst);
    Ok(())
}

/// True when the AVX2 YUY2 kernel may run: AVX2 present, `spec.width >= 8`, `0 <= m[0] <= 2.666`
/// (monotone x within the two luma/chroma windows), and 24 bytes of slack past the last sampled
/// row.
#[cfg(target_arch = "x86_64")]
fn yuy2_avx2_eligible(frame: &Yuy2Frame, inv: &Affine2x3, spec: &TensorSpec) -> bool {
    let w = frame.width;
    let h = frame.height;
    let du = (inv.m[0] * 65536.0) as i64;
    let data_need = (h - 1) * frame.stride + 2 * w + 24;
    spec.width >= 8
        && inv.m[0] >= 0.0
        && du <= 174_762
        && frame.data.len() >= data_need
        && std::arch::is_x86_feature_detected!("avx2")
}

/// Sample one YUY2 pixel with integer bilinear weights (`uc` is 16.16 fixed point).
///
/// # Safety
/// `x0 = uc >> 16` and the clamped chroma pair must lie inside the validated rows.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn yuy2_sample(
    data_ptr: *const u8,
    w: usize,
    pairs: usize,
    r0: usize,
    r1: usize,
    ify: i32,
    fy_i: i32,
    uc: i32,
) -> (f32, f32, f32) {
    let x0 = (uc >> 16) as usize;
    let x1 = (x0 + 1).min(w - 1);
    let fx_i = (uc >> 8) & 0xFF;
    let ifx = 256 - fx_i;

    let y00 = *data_ptr.add(r0 + x0 * 2) as i32;
    let y01 = *data_ptr.add(r0 + x1 * 2) as i32;
    let y10 = *data_ptr.add(r1 + x0 * 2) as i32;
    let y11 = *data_ptr.add(r1 + x1 * 2) as i32;
    let y_top = y00 * ifx + y01 * fx_i;
    let y_bot = y10 * ifx + y11 * fx_i;
    let yv = ((y_top * ify + y_bot * fy_i) >> 16) as f32;

    let cuf = (uc >> 1).min(((pairs as i32) - 1) << 16);
    let cx0 = (cuf >> 16) as usize;
    let cx1 = (cx0 + 1).min(pairs - 1);
    let cfx_i = (cuf >> 8) & 0xFF;
    let icfx = 256 - cfx_i;
    let c00 = r0 + cx0 * 4;
    let c01 = r0 + cx1 * 4;
    let c10 = r1 + cx0 * 4;
    let c11 = r1 + cx1 * 4;
    let cb_top = *data_ptr.add(c00 + 1) as i32 * icfx + *data_ptr.add(c01 + 1) as i32 * cfx_i;
    let cb_bot = *data_ptr.add(c10 + 1) as i32 * icfx + *data_ptr.add(c11 + 1) as i32 * cfx_i;
    let cb = ((cb_top * ify + cb_bot * fy_i) >> 16) as f32;
    let cr_top = *data_ptr.add(c00 + 3) as i32 * icfx + *data_ptr.add(c01 + 3) as i32 * cfx_i;
    let cr_bot = *data_ptr.add(c10 + 3) as i32 * icfx + *data_ptr.add(c11 + 3) as i32 * cfx_i;
    let cr = ((cr_top * ify + cr_bot * fy_i) >> 16) as f32;
    (yv, cb, cr)
}

fn crop_affine_yuy2_scalar(
    frame: &Yuy2Frame,
    inv: &Affine2x3,
    spec: &TensorSpec,
    dst: &mut [f32],
) {
    let m = inv.m;
    let w = frame.width;
    let h = frame.height;
    let pairs = w / 2;
    let max_u = (w - 1) as f32;
    let max_v = (h - 1) as f32;
    let data_ptr = frame.data.as_ptr();

    let nchw = spec.layout == TensorLayout::Nchw;
    let bgr = spec.order == ColorOrder::Bgr;
    let scale = if spec.unit_range { 1.0 / 255.0 } else { 1.0 };
    let plane = spec.width * spec.height;
    let dst_w = spec.width;
    let du_fixed = (m[0] * 65536.0) as i64;

    for y in 0..spec.height {
        let yf = y as f32;
        let vf = fixed16(m[4] * yf + m[5], max_v);
        let y0 = (vf >> 16) as usize;
        let y1 = (y0 + 1).min(h - 1);
        let fy_i = ((vf >> 8) & 0xFF) as i32;
        let ify = 256 - fy_i;
        let r0 = y0 * frame.stride;
        let r1 = y1 * frame.stride;

        let mut uf = fixed16(m[1] * yf + m[2], max_u);
        for x in 0..spec.width {
            let uc = uf.max(0).min((w as i64 - 1) << 16) as i32;
            // SAFETY: validated stride/dimensions, clamped indices.
            let (yv, cb, cr) = unsafe { yuy2_sample(data_ptr, w, pairs, r0, r1, ify, fy_i, uc) };
            write_rgb(
                dst,
                nchw,
                bgr,
                scale,
                plane,
                dst_w,
                x,
                y,
                yuv_to_rgb(yv, cb, cr),
            );
            uf += du_fixed;
        }
    }
}

/// AVX2 YUY2 crop for NCHW and NHWC destinations: eight destination pixels per iteration.
///
/// Packed YUY2 stores `[Y0, U, Y1, V]` per pixel pair, so luma byte `2*x` holds pixel `x` and
/// the `(Cb, Cr)` pair of chroma column `cx` sits at `4*cx + 1` / `4*cx + 3`. Each 128-bit half
/// builds a `vpshufb` mask from the per-lane source offsets: luma reads bytes `[2d, 2d+2]` of
/// one 16-byte window; chroma reads `[4d+1, 4d+3, 4d+5, 4d+7]` and, because a downscale step of
/// up to two source pixels can push `d` past 3 pairs, also shuffles a second window shifted by
/// two pairs and blends per lane. The integer bilinear and `f32` BT.601 math is identical to the
/// scalar reference, so both paths are bit-for-bit equal.
///
/// Luma reads a second 16-byte window four pixels further right and blends on `dx > 3`, so a
/// downscale step of up to 2.66 source pixels still stays inside the two windows; chroma covers
/// pair offsets up to 4 (window B holds pairs `cx+2..cx+5`, and a lane needs both its own pair
/// and the next one), which is what caps the step at 2.66.
///
/// The dispatcher only selects this path when `m[0] >= 0` (monotone x), `m[0] <= 2.666` (fixed
/// point 174_762), `spec.width >= 8`, and the frame has 24 bytes of slack past the last sampled
/// row; everything else falls back to the scalar kernel. Edge clamping is safe: `min`/`max`
/// clamping is monotone, so a chunk's source span never grows past `3 * m[0]` pixels.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn crop_affine_yuy2_avx2(
    frame: &Yuy2Frame,
    inv: &Affine2x3,
    spec: &TensorSpec,
    dst: &mut [f32],
) {
    use core::arch::x86_64::*;

    let m = inv.m;
    let w = frame.width;
    let h = frame.height;
    let pairs = w / 2;
    let max_u = (w - 1) as f32;
    let max_v = (h - 1) as f32;
    let data_ptr = frame.data.as_ptr();

    let nchw = spec.layout == TensorLayout::Nchw;
    let bgr = spec.order == ColorOrder::Bgr;
    let scale = if spec.unit_range { 1.0 / 255.0 } else { 1.0 };
    let plane = spec.width * spec.height;
    let dst_w = spec.width;
    let du_fixed = (m[0] * 65536.0) as i64;
    let max_uc = ((w as i64 - 1) << 16) as i32;
    let max_cuf = (((pairs as i64) - 1) << 16) as i32;

    let v_255 = _mm256_set1_ps(255.0);
    let v_zero = _mm256_setzero_ps();
    let v_16 = _mm256_set1_ps(16.0);
    let v_128 = _mm256_set1_ps(128.0);
    let v_yk = _mm256_set1_ps(255.0 / 219.0);
    let v_ck = _mm256_set1_ps(255.0 / 224.0);
    let v_rv = _mm256_set1_ps(1.402);
    let v_gu = _mm256_set1_ps(0.344_136);
    let v_gv = _mm256_set1_ps(0.714_136);
    let v_bu = _mm256_set1_ps(1.772);
    let v_scale = _mm256_set1_ps(scale);
    let v_256 = _mm256_set1_epi32(256);
    let v_ff = _mm256_set1_epi32(0xFF);
    let v_ffff = _mm256_set1_epi32(0xFFFF);
    let v_zero_i = _mm256_setzero_si256();
    let v_max_uc = _mm256_set1_epi32(max_uc);
    let v_max_cuf = _mm256_set1_epi32(max_cuf);
    let v_max_x = _mm256_set1_epi32(w as i32 - 1);
    let v_max_cx = _mm256_set1_epi32(pairs as i32 - 1);
    let v_lane = _mm256_setr_epi32(0, 0, 0, 0, 4, 4, 4, 4);
    let v_k = _mm256_mullo_epi32(
        _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7),
        _mm256_set1_epi32(du_fixed as i32),
    );
    let v_du8 = _mm256_set1_epi32((du_fixed * 8) as i32);
    let v_y_mul = _mm256_set1_epi32(0x0202);
    let v_y_add = _mm256_set1_epi32(0x0200);
    let v_y_shift = _mm256_set1_epi32(0x0808);
    let v_three = _mm256_set1_epi32(3);
    let v_c_mul = _mm256_set1_epi32(0x0404_0404);
    let v_c_add = _mm256_set1_epi32(0x0705_0301);
    let v_c_shift = _mm256_set1_epi32(0x0808_0808);
    let v_two = _mm256_set1_epi32(2);
    let v_rep16 = _mm256_set1_epi32(0x0001_0001);

    let dst_ptr = dst.as_mut_ptr();
    let chunks = spec.width / 8;

    for y in 0..spec.height {
        let yf = y as f32;
        let vf = fixed16(m[4] * yf + m[5], max_v);
        let y0 = (vf >> 16) as usize;
        let y1 = (y0 + 1).min(h - 1);
        let fy_i = ((vf >> 8) & 0xFF) as i32;
        let ify = 256 - fy_i;
        let r0 = y0 * frame.stride;
        let r1 = y1 * frame.stride;

        let v_ify = _mm256_set1_epi32(ify);
        let v_fy = _mm256_set1_epi32(fy_i);

        let uf_base = fixed16(m[1] * yf + m[2], max_u);
        let uf_end = uf_base + ((dst_w - 1) as i64) * du_fixed;
        let row_off = y * dst_w;

        if uf_base.abs() >= (1 << 30) || uf_end.abs() >= (1 << 30) {
            let mut uf = uf_base;
            for x in 0..spec.width {
                let uc = uf.max(0).min(max_uc as i64) as i32;
                // SAFETY: `uc` is clamped to the frame width; rows fit the validated frame.
                let (yv, cb, cr) =
                    yuy2_sample(data_ptr, w, pairs, r0, r1, ify, fy_i, uc);
                write_rgb(
                    dst,
                    nchw,
                    bgr,
                    scale,
                    plane,
                    dst_w,
                    x,
                    y,
                    yuv_to_rgb(yv, cb, cr),
                );
                uf += du_fixed;
            }
            continue;
        }

        let mut v_uf = _mm256_set1_epi32(uf_base as i32);

        for c in 0..chunks {
            let x = c * 8;
            let t = _mm256_add_epi32(v_uf, v_k);
            v_uf = _mm256_add_epi32(v_uf, v_du8);
            let uc = _mm256_min_epi32(_mm256_max_epi32(t, v_zero_i), v_max_uc);

            let x0 = _mm256_srli_epi32(uc, 16);
            let fx = _mm256_and_si256(_mm256_srli_epi32(uc, 8), v_ff);
            let ifx = _mm256_sub_epi32(v_256, fx);
            let m_last = _mm256_cmpeq_epi32(x0, v_max_x);

            let cuf = _mm256_min_epi32(_mm256_srli_epi32(uc, 1), v_max_cuf);
            let cx0 = _mm256_srli_epi32(cuf, 16);
            let cfx = _mm256_and_si256(_mm256_srli_epi32(cuf, 8), v_ff);
            let icfx = _mm256_sub_epi32(v_256, cfx);
            let m_last_c = _mm256_cmpeq_epi32(cx0, v_max_cx);

            let x_base = _mm256_permutevar8x32_epi32(x0, v_lane);
            let dx = _mm256_sub_epi32(x0, x_base);
            let mask_y = _mm256_add_epi32(_mm256_mullo_epi32(dx, v_y_mul), v_y_add);
            let mask_yb = _mm256_sub_epi32(mask_y, v_y_shift);
            let m_use_yb = _mm256_cmpgt_epi32(dx, v_three);
            let c_base = _mm256_permutevar8x32_epi32(cx0, v_lane);
            let dc = _mm256_sub_epi32(cx0, c_base);
            let mask_c = _mm256_add_epi32(_mm256_mullo_epi32(dc, v_c_mul), v_c_add);
            let mask_cb = _mm256_sub_epi32(mask_c, v_c_shift);
            let m_use_b = _mm256_cmpgt_epi32(dc, v_two);

            let x_lo = _mm_cvtsi128_si32(_mm256_castsi256_si128(x0)) as usize;
            let x_hi = _mm_cvtsi128_si32(_mm256_extracti128_si256(x0, 1)) as usize;
            let cx_lo = _mm_cvtsi128_si32(_mm256_castsi256_si128(cx0)) as usize;
            let cx_hi = _mm_cvtsi128_si32(_mm256_extracti128_si256(cx0, 1)) as usize;

            // SAFETY: the dispatcher guarantees 24 bytes of slack past the last sampled row, so
            // every 16-byte window (luma at 2*x and 2*(x+4), chroma at 4*cx and 4*(cx+2)) stays
            // in the slice.
            let (s0, s1) = unsafe {
                (
                    _mm256_inserti128_si256(
                        _mm256_castsi128_si256(_mm_loadu_si128(
                            data_ptr.add(r0 + x_lo * 2) as *const __m128i
                        )),
                        _mm_loadu_si128(data_ptr.add(r0 + x_hi * 2) as *const __m128i),
                        1,
                    ),
                    _mm256_inserti128_si256(
                        _mm256_castsi128_si256(_mm_loadu_si128(
                            data_ptr.add(r1 + x_lo * 2) as *const __m128i
                        )),
                        _mm_loadu_si128(data_ptr.add(r1 + x_hi * 2) as *const __m128i),
                        1,
                    ),
                )
            };
            let (s0b, s1b) = unsafe {
                (
                    _mm256_inserti128_si256(
                        _mm256_castsi128_si256(_mm_loadu_si128(
                            data_ptr.add(r0 + (x_lo + 4) * 2) as *const __m128i
                        )),
                        _mm_loadu_si128(data_ptr.add(r0 + (x_hi + 4) * 2) as *const __m128i),
                        1,
                    ),
                    _mm256_inserti128_si256(
                        _mm256_castsi128_si256(_mm_loadu_si128(
                            data_ptr.add(r1 + (x_lo + 4) * 2) as *const __m128i
                        )),
                        _mm_loadu_si128(data_ptr.add(r1 + (x_hi + 4) * 2) as *const __m128i),
                        1,
                    ),
                )
            };
            let w0 = _mm256_blendv_epi8(
                _mm256_shuffle_epi8(s0, mask_y),
                _mm256_shuffle_epi8(s0b, mask_yb),
                m_use_yb,
            );
            let w1 = _mm256_blendv_epi8(
                _mm256_shuffle_epi8(s1, mask_y),
                _mm256_shuffle_epi8(s1b, mask_yb),
                m_use_yb,
            );
            let y00 = _mm256_and_si256(w0, v_ff);
            let y01 = _mm256_and_si256(_mm256_srli_epi32(w0, 8), v_ff);
            let y10 = _mm256_and_si256(w1, v_ff);
            let y11 = _mm256_and_si256(_mm256_srli_epi32(w1, 8), v_ff);
            let y01 = _mm256_blendv_epi8(y01, y00, m_last);
            let y11 = _mm256_blendv_epi8(y11, y10, m_last);

            let (q0a, q0b, q1a, q1b) = unsafe {
                (
                    _mm256_shuffle_epi8(
                        _mm256_inserti128_si256(
                            _mm256_castsi128_si256(_mm_loadu_si128(
                                data_ptr.add(r0 + cx_lo * 4) as *const __m128i
                            )),
                            _mm_loadu_si128(data_ptr.add(r0 + cx_hi * 4) as *const __m128i),
                            1,
                        ),
                        mask_c,
                    ),
                    _mm256_shuffle_epi8(
                        _mm256_inserti128_si256(
                            _mm256_castsi128_si256(_mm_loadu_si128(
                                data_ptr.add(r0 + (cx_lo + 2) * 4) as *const __m128i
                            )),
                            _mm_loadu_si128(data_ptr.add(r0 + (cx_hi + 2) * 4) as *const __m128i),
                            1,
                        ),
                        mask_cb,
                    ),
                    _mm256_shuffle_epi8(
                        _mm256_inserti128_si256(
                            _mm256_castsi128_si256(_mm_loadu_si128(
                                data_ptr.add(r1 + cx_lo * 4) as *const __m128i
                            )),
                            _mm_loadu_si128(data_ptr.add(r1 + cx_hi * 4) as *const __m128i),
                            1,
                        ),
                        mask_c,
                    ),
                    _mm256_shuffle_epi8(
                        _mm256_inserti128_si256(
                            _mm256_castsi128_si256(_mm_loadu_si128(
                                data_ptr.add(r1 + (cx_lo + 2) * 4) as *const __m128i
                            )),
                            _mm_loadu_si128(data_ptr.add(r1 + (cx_hi + 2) * 4) as *const __m128i),
                            1,
                        ),
                        mask_cb,
                    ),
                )
            };
            let q0 = _mm256_blendv_epi8(q0a, q0b, m_use_b);
            let q1 = _mm256_blendv_epi8(q1a, q1b, m_use_b);
            let q0 = _mm256_blendv_epi8(
                q0,
                _mm256_mullo_epi32(_mm256_and_si256(q0, v_ffff), v_rep16),
                m_last_c,
            );
            let q1 = _mm256_blendv_epi8(
                q1,
                _mm256_mullo_epi32(_mm256_and_si256(q1, v_ffff), v_rep16),
                m_last_c,
            );

            let cb00 = _mm256_and_si256(q0, v_ff);
            let cr00 = _mm256_and_si256(_mm256_srli_epi32(q0, 8), v_ff);
            let cb01 = _mm256_and_si256(_mm256_srli_epi32(q0, 16), v_ff);
            let cr01 = _mm256_srli_epi32(q0, 24);
            let cb10 = _mm256_and_si256(q1, v_ff);
            let cr10 = _mm256_and_si256(_mm256_srli_epi32(q1, 8), v_ff);
            let cb11 = _mm256_and_si256(_mm256_srli_epi32(q1, 16), v_ff);
            let cr11 = _mm256_srli_epi32(q1, 24);

            let y_top = _mm256_add_epi32(_mm256_mullo_epi32(y00, ifx), _mm256_mullo_epi32(y01, fx));
            let y_bot = _mm256_add_epi32(_mm256_mullo_epi32(y10, ifx), _mm256_mullo_epi32(y11, fx));
            let yv_i = _mm256_srai_epi32(
                _mm256_add_epi32(
                    _mm256_mullo_epi32(y_top, v_ify),
                    _mm256_mullo_epi32(y_bot, v_fy),
                ),
                16,
            );
            let yv = _mm256_cvtepi32_ps(yv_i);

            let cb_top =
                _mm256_add_epi32(_mm256_mullo_epi32(cb00, icfx), _mm256_mullo_epi32(cb01, cfx));
            let cb_bot =
                _mm256_add_epi32(_mm256_mullo_epi32(cb10, icfx), _mm256_mullo_epi32(cb11, cfx));
            let cb_i = _mm256_srai_epi32(
                _mm256_add_epi32(
                    _mm256_mullo_epi32(cb_top, v_ify),
                    _mm256_mullo_epi32(cb_bot, v_fy),
                ),
                16,
            );
            let cb = _mm256_cvtepi32_ps(cb_i);

            let cr_top =
                _mm256_add_epi32(_mm256_mullo_epi32(cr00, icfx), _mm256_mullo_epi32(cr01, cfx));
            let cr_bot =
                _mm256_add_epi32(_mm256_mullo_epi32(cr10, icfx), _mm256_mullo_epi32(cr11, cfx));
            let cr_i = _mm256_srai_epi32(
                _mm256_add_epi32(
                    _mm256_mullo_epi32(cr_top, v_ify),
                    _mm256_mullo_epi32(cr_bot, v_fy),
                ),
                16,
            );
            let cr = _mm256_cvtepi32_ps(cr_i);

            let yf_v = _mm256_mul_ps(_mm256_sub_ps(yv, v_16), v_yk);
            let u_v = _mm256_mul_ps(_mm256_sub_ps(cb, v_128), v_ck);
            let v_v = _mm256_mul_ps(_mm256_sub_ps(cr, v_128), v_ck);

            let mut r = _mm256_add_ps(yf_v, _mm256_mul_ps(v_rv, v_v));
            let g = _mm256_sub_ps(
                _mm256_sub_ps(yf_v, _mm256_mul_ps(v_gu, u_v)),
                _mm256_mul_ps(v_gv, v_v),
            );
            let mut b = _mm256_add_ps(yf_v, _mm256_mul_ps(v_bu, u_v));

            r = _mm256_mul_ps(_mm256_max_ps(_mm256_min_ps(r, v_255), v_zero), v_scale);
            let g = _mm256_mul_ps(_mm256_max_ps(_mm256_min_ps(g, v_255), v_zero), v_scale);
            b = _mm256_mul_ps(_mm256_max_ps(_mm256_min_ps(b, v_255), v_zero), v_scale);

            if bgr {
                core::mem::swap(&mut r, &mut b);
            }

            let idx = row_off + x;
            if nchw {
                _mm256_storeu_ps(dst_ptr.add(idx), r);
                _mm256_storeu_ps(dst_ptr.add(plane + idx), g);
                _mm256_storeu_ps(dst_ptr.add(2 * plane + idx), b);
            } else {
                let mut rr = [0.0f32; 8];
                let mut gg = [0.0f32; 8];
                let mut bb = [0.0f32; 8];
                _mm256_storeu_ps(rr.as_mut_ptr(), r);
                _mm256_storeu_ps(gg.as_mut_ptr(), g);
                _mm256_storeu_ps(bb.as_mut_ptr(), b);
                let o = idx * 3;
                for i in 0..8 {
                    *dst_ptr.add(o + i * 3) = rr[i];
                    *dst_ptr.add(o + i * 3 + 1) = gg[i];
                    *dst_ptr.add(o + i * 3 + 2) = bb[i];
                }
            }
        }

        let tail = chunks * 8;
        for x in tail..spec.width {
            let uf = uf_base + (x as i64) * du_fixed;
            let uc = uf.max(0).min(max_uc as i64) as i32;
            // SAFETY: `uc` is clamped to the frame width; rows fit the validated frame.
            let (yv, cb, cr) = yuy2_sample(data_ptr, w, pairs, r0, r1, ify, fy_i, uc);
            write_rgb(
                dst,
                nchw,
                bgr,
                scale,
                plane,
                dst_w,
                x,
                y,
                yuv_to_rgb(yv, cb, cr),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_nv12<'a>(y: &'a [u8], uv: &'a [u8]) -> Nv12Frame<'a> {
        Nv12Frame {
            y,
            uv,
            width: 4,
            height: 4,
            y_stride: 4,
            uv_stride: 4,
        }
    }

    #[test]
    fn tensor_buffer_is_64_byte_aligned() {
        let buf = TensorBuffer::new(1024);
        assert_eq!(buf.as_ptr() as usize % TENSOR_ALIGN, 0);
        assert_eq!(buf.len(), 1024);
    }

    #[test]
    fn nv12_white_and_black_map_to_unit_range() {
        let mut out = vec![0.0f32; 12];
        let spec = TensorSpec {
            width: 2,
            height: 2,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: true,
        };

        let y_white = [235u8; 16];
        let uv = [128u8; 8];
        let frame = solid_nv12(&y_white, &uv);
        crop_affine_nv12(&frame, &Affine2x3::IDENTITY, &spec, &mut out).unwrap();
        for &v in &out[..12] {
            assert!((v - 1.0).abs() < 0.01, "white = {v}");
        }

        let y_black = [16u8; 16];
        let frame = solid_nv12(&y_black, &uv);
        crop_affine_nv12(&frame, &Affine2x3::IDENTITY, &spec, &mut out).unwrap();
        for &v in &out[..12] {
            assert!(v.abs() < 0.01, "black = {v}");
        }
    }

    #[test]
    fn nv12_red_respects_order_and_layout() {
        let y = [81u8; 16];
        let mut uv = [0u8; 8];
        for i in 0..4 {
            uv[i * 2] = 90; // Cb
            uv[i * 2 + 1] = 240; // Cr
        }
        let frame = solid_nv12(&y, &uv);

        let mut nchw_rgb = vec![0.0f32; 12];
        let spec = TensorSpec {
            width: 2,
            height: 2,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: false,
        };
        crop_affine_nv12(&frame, &Affine2x3::IDENTITY, &spec, &mut nchw_rgb).unwrap();
        assert!(nchw_rgb[0] > 240.0 && nchw_rgb[4] < 10.0 && nchw_rgb[8] < 10.0);

        let mut nhwc_bgr = vec![0.0f32; 12];
        let spec_bgr = TensorSpec {
            layout: TensorLayout::Nhwc,
            order: ColorOrder::Bgr,
            ..spec
        };
        crop_affine_nv12(&frame, &Affine2x3::IDENTITY, &spec_bgr, &mut nhwc_bgr).unwrap();
        assert!(nhwc_bgr[0] < 10.0 && nhwc_bgr[1] < 10.0 && nhwc_bgr[2] > 240.0);
    }

    #[test]
    fn yuy2_red_converts_like_nv12() {
        // 2 pixels per 4 bytes: Y0=81, U=90, Y1=81, V=240
        let row = [81u8, 90, 81, 240];
        let data: Vec<u8> = row.iter().copied().cycle().take(4 * 8).collect();
        let frame = Yuy2Frame {
            data: &data,
            width: 4,
            height: 4,
            stride: 8,
        };
        let spec = TensorSpec {
            width: 2,
            height: 2,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: false,
        };
        let mut out = vec![0.0f32; spec.len()];
        crop_affine_yuy2(&frame, &Affine2x3::IDENTITY, &spec, &mut out).unwrap();
        assert!(out[0] > 240.0 && out[4] < 10.0 && out[8] < 10.0);
    }

    #[test]
    fn identity_crop_matches_direct_conversion() {
        let y: Vec<u8> = (0..16u8).map(|i| 16 + i * 12).collect();
        let uv = [128u8; 8];
        let frame = solid_nv12(&y, &uv);
        let spec = TensorSpec {
            width: 4,
            height: 4,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: false,
        };
        let mut out = vec![0.0f32; spec.len()];
        crop_affine_nv12(&frame, &Affine2x3::IDENTITY, &spec, &mut out).unwrap();
        let plane = 16;
        for py in 0..4 {
            for px in 0..4 {
                let yv = frame.y[py * 4 + px] as f32;
                let expect = yuv_to_rgb(yv, 128.0, 128.0);
                let idx = py * 4 + px;
                assert!((out[idx] - expect[0]).abs() < 0.01);
                assert!((out[plane + idx] - expect[1]).abs() < 0.01);
                assert!((out[2 * plane + idx] - expect[2]).abs() < 0.01);
            }
        }
    }

    #[test]
    fn chroma_is_interpolated_on_the_half_resolution_grid() {
        // 4x2 NV12: constant luma, chroma pair 0 = (128,128), pair 1 = (200,200).
        let y = [235u8; 8];
        let uv = [128u8, 128, 200, 200];
        let frame = Nv12Frame {
            y: &y,
            uv: &uv,
            width: 4,
            height: 2,
            y_stride: 4,
            uv_stride: 4,
        };
        let spec = TensorSpec {
            width: 4,
            height: 2,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: false,
        };
        let mut out = vec![0.0f32; spec.len()];
        crop_affine_nv12(&frame, &Affine2x3::IDENTITY, &spec, &mut out).unwrap();
        // Pixel x=1 sits halfway between the two chroma samples -> (164,164).
        let expect = yuv_to_rgb(235.0, 164.0, 164.0);
        assert!((out[1] - expect[0]).abs() < 0.05, "r={}", out[1]);
        assert!((out[8 + 1] - expect[1]).abs() < 0.05, "g={}", out[8 + 1]);
        assert!((out[16 + 1] - expect[2]).abs() < 0.05, "b={}", out[16 + 1]);
    }

    #[test]
    fn crop_region_reads_expected_source_window() {
        // 8x8 luma ramp, crop a 2x2 window at source (2..3, 3..4).
        let y: Vec<u8> = (0..64u8).map(|i| 16 + i * 3).collect();
        let uv = [128u8; 32];
        let frame = Nv12Frame {
            y: &y,
            uv: &uv,
            width: 8,
            height: 8,
            y_stride: 8,
            uv_stride: 8,
        };
        let inv = Affine2x3 {
            m: [1.0, 0.0, 2.0, 0.0, 1.0, 3.0],
        };
        let spec = TensorSpec {
            width: 2,
            height: 2,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: false,
        };
        let mut out = vec![0.0f32; spec.len()];
        crop_affine_nv12(&frame, &inv, &spec, &mut out).unwrap();
        for dy in 0..2 {
            for dx in 0..2 {
                let src = (3 + dy) * 8 + (2 + dx);
                let expect = yuv_to_rgb(y[src] as f32, 128.0, 128.0);
                let idx = dy * 2 + dx;
                assert!((out[idx] - expect[0]).abs() < 0.01, "pixel ({dx},{dy})");
            }
        }
    }

    #[test]
    fn negative_step_clamps_to_frame_edges() {
        // 6x4 luma ramp; affine x -> 3 - x, so x=4,5 map to negative u and must clamp to 0.
        let y: Vec<u8> = (0..24u8).map(|i| 16 + (i % 20) * 10).collect();
        let uv = [128u8; 12];
        let frame = Nv12Frame {
            y: &y,
            uv: &uv,
            width: 6,
            height: 4,
            y_stride: 6,
            uv_stride: 6,
        };
        let inv = Affine2x3 {
            m: [-1.0, 0.0, 3.0, 0.0, 1.0, 0.0],
        };
        let spec = TensorSpec {
            width: 6,
            height: 4,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: false,
        };
        let mut out = vec![0.0f32; spec.len()];
        crop_affine_nv12(&frame, &inv, &spec, &mut out).unwrap();
        for py in 0..4 {
            for px in 0..6 {
                let src_x = (3i32 - px as i32).max(0) as usize;
                let expect = yuv_to_rgb(y[py * 6 + src_x] as f32, 128.0, 128.0);
                let idx = py * 6 + px;
                assert!((out[idx] - expect[0]).abs() < 0.01, "px={px} py={py}");
            }
        }
    }

    #[test]
    fn rejects_short_destination_and_odd_frames() {
        let y = [235u8; 16];
        let uv = [128u8; 8];
        let frame = solid_nv12(&y, &uv);
        let spec = TensorSpec::face_landmarker_256();
        let mut small = vec![0.0f32; 10];
        assert!(matches!(
            crop_affine_nv12(&frame, &Affine2x3::IDENTITY, &spec, &mut small),
            Err(PixelError::DestinationTooSmall { .. })
        ));

        let odd = Nv12Frame {
            width: 3,
            height: 4,
            ..frame
        };
        let spec = TensorSpec {
            width: 3,
            height: 4,
            ..spec
        };
        let mut out = vec![0.0f32; 4 * 3 * 3];
        assert_eq!(
            crop_affine_nv12(&odd, &Affine2x3::IDENTITY, &spec, &mut out),
            Err(PixelError::OddDimensions)
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_matches_scalar_bit_for_bit() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let (w, h) = (96usize, 64usize);
        let y_stride = w + 16;
        let uv_stride = w + 16;
        let y: Vec<u8> = (0..y_stride * h)
            .map(|i| 16 + ((i * 37 + (i / y_stride) * 11) % 220) as u8)
            .collect();
        let uv: Vec<u8> = (0..uv_stride * (h / 2))
            .map(|i| {
                if i % 2 == 0 {
                    64 + (i * 5 % 128) as u8
                } else {
                    192 - (i * 3 % 120) as u8
                }
            })
            .collect();
        let frame = Nv12Frame {
            y: &y,
            uv: &uv,
            width: w,
            height: h,
            y_stride,
            uv_stride,
        };

        // Rotation + downscale whose inverse maps a 40x32 source window into 37x29 dest
        // pixels (five tail columns past the last full AVX2 chunk).
        let c = 0.8f32;
        let s = 0.6f32;
        let affines = [
            Affine2x3 {
                m: [c, -s, 8.0, s, c, 12.0],
            },
            Affine2x3 {
                m: [-1.4, 0.0, 70.0, 0.0, 1.4, 4.0],
            },
            Affine2x3::IDENTITY,
        ];
        let specs = [
            TensorSpec {
                width: 37,
                height: 29,
                layout: TensorLayout::Nchw,
                order: ColorOrder::Rgb,
                unit_range: true,
            },
            TensorSpec {
                width: 37,
                height: 29,
                layout: TensorLayout::Nchw,
                order: ColorOrder::Bgr,
                unit_range: false,
            },
            TensorSpec {
                width: 64,
                height: 48,
                layout: TensorLayout::Nchw,
                order: ColorOrder::Rgb,
                unit_range: false,
            },
            TensorSpec {
                width: 37,
                height: 29,
                layout: TensorLayout::Nhwc,
                order: ColorOrder::Rgb,
                unit_range: true,
            },
            TensorSpec {
                width: 64,
                height: 48,
                layout: TensorLayout::Nhwc,
                order: ColorOrder::Bgr,
                unit_range: false,
            },
        ];

        for inv in &affines {
            for spec in &specs {
                let mut avx = vec![0.0f32; spec.len()];
                let mut scalar = vec![0.0f32; spec.len()];
                crop_affine_nv12(&frame, inv, spec, &mut avx).unwrap();
                crop_affine_nv12_scalar(&frame, inv, spec, &mut scalar);
                for (i, (a, b)) in avx.iter().zip(scalar.iter()).enumerate() {
                    assert_eq!(a.to_bits(), b.to_bits(), "lane {i}: avx2={a} scalar={b}");
                }
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn yuy2_avx2_matches_scalar_bit_for_bit() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let (w, h) = (96usize, 64usize);
        let stride = w * 2 + 8;
        // Packed [Y0, U, Y1, V] with 32 bytes of slack past the last row for the 16-byte windows.
        let data: Vec<u8> = (0..stride * h + 32)
            .map(|i| {
                if i >= stride * h {
                    return 0;
                }
                let col = i % stride;
                if col >= w * 2 {
                    return 128;
                }
                let pair_byte = col % 4;
                if pair_byte == 0 || pair_byte == 2 {
                    16 + ((i * 29 + (i / stride) * 13) % 220) as u8
                } else if pair_byte == 1 {
                    64 + ((i * 5) % 128) as u8
                } else {
                    192 - ((i * 3) % 120) as u8
                }
            })
            .collect();
        let frame = Yuy2Frame {
            data: &data,
            width: w,
            height: h,
            stride,
        };

        let c = 0.8f32;
        let s = 0.6f32;
        let affines = [
            Affine2x3 {
                m: [c, -s, 8.0, s, c, 12.0],
            },
            Affine2x3 {
                m: [1.6, 0.0, 10.0, 0.0, 1.6, 6.0],
            },
            Affine2x3 {
                m: [-1.4, 0.0, 70.0, 0.0, 1.4, 4.0],
            },
            Affine2x3 {
                m: [2.5, 0.0, 3.0, 0.0, 2.5, 3.0],
            },
            Affine2x3 {
                m: [3.0, 0.0, 0.0, 0.0, 3.0, 0.0],
            },
            Affine2x3 {
                m: [3.4, 0.0, 0.0, 0.0, 3.4, 0.0],
            },
            Affine2x3::IDENTITY,
        ];
        let specs = [
            TensorSpec {
                width: 37,
                height: 29,
                layout: TensorLayout::Nchw,
                order: ColorOrder::Rgb,
                unit_range: true,
            },
            TensorSpec {
                width: 37,
                height: 29,
                layout: TensorLayout::Nchw,
                order: ColorOrder::Bgr,
                unit_range: false,
            },
            TensorSpec {
                width: 64,
                height: 48,
                layout: TensorLayout::Nchw,
                order: ColorOrder::Rgb,
                unit_range: false,
            },
            TensorSpec {
                width: 37,
                height: 29,
                layout: TensorLayout::Nhwc,
                order: ColorOrder::Rgb,
                unit_range: true,
            },
            TensorSpec {
                width: 64,
                height: 48,
                layout: TensorLayout::Nhwc,
                order: ColorOrder::Bgr,
                unit_range: false,
            },
        ];

        let mut avx2_cases = 0usize;
        for inv in &affines {
            for spec in &specs {
                let mut fast = vec![0.0f32; spec.len()];
                let mut scalar = vec![0.0f32; spec.len()];
                crop_affine_yuy2(&frame, inv, spec, &mut fast).unwrap();
                crop_affine_yuy2_scalar(&frame, inv, spec, &mut scalar);
                for (i, (a, b)) in fast.iter().zip(scalar.iter()).enumerate() {
                    assert_eq!(
                        a.to_bits(),
                        b.to_bits(),
                        "lane {i} (m0={}): avx2={a} scalar={b}",
                        inv.m[0]
                    );
                }
                if yuy2_avx2_eligible(&frame, inv, spec) {
                    let mut direct = vec![0.0f32; spec.len()];
                    unsafe { crop_affine_yuy2_avx2(&frame, inv, spec, &mut direct) };
                    for (a, b) in direct.iter().zip(scalar.iter()) {
                        assert_eq!(a.to_bits(), b.to_bits(), "direct kernel m0={}", inv.m[0]);
                    }
                    avx2_cases += 1;
                }
            }
        }
        assert!(avx2_cases >= 15, "expected AVX2 coverage, got {avx2_cases}");
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn yuy2_avx2_matches_scalar_randomized() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut avx2_cases = 0usize;
        let mut scalar_cases = 0usize;
        for seed in [0x9E37_79B9_7F4A_7C15u64, 0x1234_5678_9ABC_DEF1, 0xDEAD_BEEF_CAFE_F00D, 0x0F1E_2D3C_4B5A_6978] {
        let mut state = seed;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        for _ in 0..260 {
            let w = 16 + 2 * (next() % 60) as usize;
            let h = 8 + (next() % 56) as usize;
            let row_pad = (next() % 24) as usize;
            let stride = w * 2 + row_pad;
            let tail = (next() % 48) as usize;
            let data: Vec<u8> = (0..stride * h + tail).map(|_| (next() & 0xFF) as u8).collect();
            let frame = Yuy2Frame {
                data: &data,
                width: w,
                height: h,
                stride,
            };

            let tw = 8 + (next() % 72) as usize;
            let th = 1 + (next() % 48) as usize;
            let layout = if next() & 1 == 0 {
                TensorLayout::Nchw
            } else {
                TensorLayout::Nhwc
            };
            let order = if next() & 1 == 0 {
                ColorOrder::Rgb
            } else {
                ColorOrder::Bgr
            };
            let spec = TensorSpec {
                width: tw,
                height: th,
                layout,
                order,
                unit_range: next() & 1 == 0,
            };

            // Scale spans mirrors, identity, upscales and downscales up to 3.0.
            let m0 = -1.5 + 4.5 * ((next() % 1000) as f32 / 1000.0);
            let m1 = ((next() % 401) as f32 / 1000.0 - 0.2) * m0.abs().max(0.5);
            let m2 = ((next() % 1000) as f32 / 1000.0) * w as f32 - tw as f32 * m0 * 0.5;
            let m5 = ((next() % 1000) as f32 / 1000.0) * h as f32 - th as f32 * m0 * 0.5;
            let inv = Affine2x3 {
                m: [m0, m1, m2, -m1, m0, m5],
            };

            let mut fast = vec![0.0f32; spec.len()];
            let mut scalar = vec![0.0f32; spec.len()];
            crop_affine_yuy2(&frame, &inv, &spec, &mut fast).unwrap();
            crop_affine_yuy2_scalar(&frame, &inv, &spec, &mut scalar);
            for (i, (a, b)) in fast.iter().zip(scalar.iter()).enumerate() {
                assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "case lane {i} (m0={m0}, w={w}, h={h}, stride={stride}, tail={tail}, \
                     tw={tw}, th={th}): fast={a} scalar={b}"
                );
            }

            if yuy2_avx2_eligible(&frame, &inv, &spec) {
                let mut direct = vec![0.0f32; spec.len()];
                unsafe { crop_affine_yuy2_avx2(&frame, &inv, &spec, &mut direct) };
                for (a, b) in direct.iter().zip(scalar.iter()) {
                    assert_eq!(a.to_bits(), b.to_bits(), "direct kernel m0={m0}");
                }
                avx2_cases += 1;
            } else {
                scalar_cases += 1;
            }
        }
        }
        assert!(avx2_cases >= 160, "expected AVX2 coverage, got {avx2_cases}");
        assert!(scalar_cases >= 160, "expected fallback coverage, got {scalar_cases}");
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn nv12_avx2_matches_scalar_randomized() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut avx2_cases = 0usize;
        let mut scalar_cases = 0usize;
        for seed in [
            0x9E37_79B9_7F4A_7C15u64,
            0x1234_5678_9ABC_DEF1,
            0xDEAD_BEEF_CAFE_F00D,
            0x0F1E_2D3C_4B5A_6978,
        ] {
            let mut state = seed;
            let mut next = move || {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (state >> 33) as u32
            };
            for _ in 0..260 {
                let w = 16 + 2 * (next() % 60) as usize;
                let h = 8 + 2 * (next() % 28) as usize;
                let y_stride = w + (next() % 24) as usize;
                let uv_stride = w + (next() % 24) as usize;
                let tail = (next() % 48) as usize;
                let y: Vec<u8> = (0..y_stride * h + tail).map(|_| (next() & 0xFF) as u8).collect();
                let uv: Vec<u8> = (0..uv_stride * (h / 2) + tail)
                    .map(|_| (next() & 0xFF) as u8)
                    .collect();
                let frame = Nv12Frame {
                    y: &y,
                    uv: &uv,
                    width: w,
                    height: h,
                    y_stride,
                    uv_stride,
                };

                let tw = 8 + (next() % 72) as usize;
                let th = 1 + (next() % 48) as usize;
                let layout = if next() & 1 == 0 {
                    TensorLayout::Nchw
                } else {
                    TensorLayout::Nhwc
                };
                let order = if next() & 1 == 0 {
                    ColorOrder::Rgb
                } else {
                    ColorOrder::Bgr
                };
                let spec = TensorSpec {
                    width: tw,
                    height: th,
                    layout,
                    order,
                    unit_range: next() & 1 == 0,
                };

                // Scale spans mirrors, identity, upscales and downscales up to 4.0.
                let m0 = -1.5 + 5.5 * ((next() % 1000) as f32 / 1000.0);
                let m1 = ((next() % 401) as f32 / 1000.0 - 0.2) * m0.abs().max(0.5);
                let m2 = ((next() % 1000) as f32 / 1000.0) * w as f32 - tw as f32 * m0 * 0.5;
                let m5 = ((next() % 1000) as f32 / 1000.0) * h as f32 - th as f32 * m0 * 0.5;
                let inv = Affine2x3 {
                    m: [m0, m1, m2, -m1, m0, m5],
                };

                let mut fast = vec![0.0f32; spec.len()];
                let mut scalar = vec![0.0f32; spec.len()];
                crop_affine_nv12(&frame, &inv, &spec, &mut fast).unwrap();
                crop_affine_nv12_scalar(&frame, &inv, &spec, &mut scalar);
                for (i, (a, b)) in fast.iter().zip(scalar.iter()).enumerate() {
                    assert_eq!(
                        a.to_bits(),
                        b.to_bits(),
                        "nv12 lane {i} (m0={m0}, w={w}, h={h}, y_stride={y_stride}, \
                         uv_stride={uv_stride}, tail={tail}, tw={tw}, th={th}): fast={a} scalar={b}"
                    );
                }

                let du = (m0 * 65536.0) as i64;
                let y_need = (h - 1) * y_stride + w + 15;
                let uv_need = (h / 2 - 1) * uv_stride + w + 14;
                if m0 >= 0.0 && du <= 262_144 && y.len() >= y_need && uv.len() >= uv_need {
                    let mut direct = vec![0.0f32; spec.len()];
                    unsafe { crop_affine_nv12_avx2(&frame, &inv, &spec, &mut direct) };
                    for (a, b) in direct.iter().zip(scalar.iter()) {
                        assert_eq!(a.to_bits(), b.to_bits(), "nv12 direct kernel m0={m0}");
                    }
                    avx2_cases += 1;
                } else {
                    scalar_cases += 1;
                }
            }
        }
        assert!(avx2_cases >= 160, "expected AVX2 coverage, got {avx2_cases}");
        assert!(scalar_cases >= 160, "expected fallback coverage, got {scalar_cases}");
    }

    /// Both kernels interpolate chroma on their own format's grid: NV12 is 4:2:0 (half height),
    /// YUY2 is 4:2:2 (full height). When the chroma is constant down each column both grids see
    /// the same samples, so the two crops must be bit-for-bit equal.
    #[test]
    fn nv12_and_yuy2_crops_match_for_vertically_constant_chroma() {
        let (w, h) = (96usize, 48usize);
        let mut y = vec![0u8; w * h + 32];
        let mut uv = vec![0u8; w * (h / 2) + 32];
        for (i, slot) in y.iter_mut().take(w * h).enumerate() {
            *slot = (16 + ((i * 37 + (i / w) * 11) % 220)) as u8;
        }
        for row in 0..h / 2 {
            for col in 0..w {
                uv[row * w + col] = (60 + ((col * 7 + 3) % 140)) as u8;
            }
        }
        // Pack YUY2 [Y0, U, Y1, V] per pair; every row carries the same column chroma (4:2:2).
        let stride = w * 2;
        let mut packed = vec![0u8; stride * h + 32];
        for row in 0..h {
            for p in 0..w / 2 {
                let o = row * stride + p * 4;
                packed[o] = y[row * w + 2 * p];
                packed[o + 1] = uv[2 * p];
                packed[o + 2] = y[row * w + 2 * p + 1];
                packed[o + 3] = uv[2 * p + 1];
            }
        }
        let nv12 = Nv12Frame {
            y: &y,
            uv: &uv,
            width: w,
            height: h,
            y_stride: w,
            uv_stride: w,
        };
        let yuy2 = Yuy2Frame {
            data: &packed,
            width: w,
            height: h,
            stride,
        };
        let specs = [
            TensorSpec {
                width: 32,
                height: 32,
                layout: TensorLayout::Nchw,
                order: ColorOrder::Rgb,
                unit_range: true,
            },
            TensorSpec {
                width: 48,
                height: 24,
                layout: TensorLayout::Nhwc,
                order: ColorOrder::Bgr,
                unit_range: false,
            },
        ];
        let affines = [
            Affine2x3 {
                m: [1.4, 0.0, 8.0, 0.0, 1.4, 6.0],
            },
            Affine2x3 {
                m: [2.5, 0.0, 0.0, 0.0, 2.5, 0.0],
            },
            Affine2x3 {
                m: [0.8, -0.6, 30.0, 0.6, 0.8, 6.0],
            },
            Affine2x3::IDENTITY,
        ];
        let mut compared = 0usize;
        for inv in &affines {
            for spec in &specs {
                let mut a = vec![0.0f32; spec.len()];
                let mut b = vec![0.0f32; spec.len()];
                FrameRef::Nv12(nv12).crop_affine(inv, spec, &mut a).unwrap();
                FrameRef::Yuy2(yuy2).crop_affine(inv, spec, &mut b).unwrap();
                for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                    assert_eq!(
                        x.to_bits(),
                        y.to_bits(),
                        "lane {i} m0={} spec {}x{}: nv12={x} yuy2={y}",
                        inv.m[0],
                        spec.width,
                        spec.height
                    );
                }
                compared += 1;
            }
        }
        assert_eq!(compared, 8);
    }
}

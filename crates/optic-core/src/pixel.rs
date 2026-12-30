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

    /// YuNet face detector: BGR, `[0, 255]`, `[1, 3, 240, 320]`.
    pub const fn yunet_320x240() -> Self {
        Self {
            width: 320,
            height: 240,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Bgr,
            unit_range: false,
        }
    }

    /// Face Landmarker: RGB, `[0, 1]`, `[1, 3, 256, 256]`.
    pub const fn face_landmarker_256() -> Self {
        Self {
            width: 256,
            height: 256,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: true,
        }
    }

    /// Palm detector: RGB, `[0, 1]`, `[1, 3, 192, 192]`.
    pub const fn palm_192() -> Self {
        Self {
            width: 192,
            height: 192,
            layout: TensorLayout::Nchw,
            order: ColorOrder::Rgb,
            unit_range: true,
        }
    }

    /// Hand landmarker: RGB, `[0, 1]`, `[1, 3, 224, 224]`.
    pub const fn hand_224() -> Self {
        Self {
            width: 224,
            height: 224,
            layout: TensorLayout::Nchw,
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
    [r.min(255.0).max(0.0), g.min(255.0).max(0.0), b.min(255.0).max(0.0)]
}

#[inline(always)]
fn fixed16(v: f32, max: f32) -> i64 {
    ((v.min(max).max(0.0)) * 65536.0) as i64
}

#[inline(always)]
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

fn validate_nv12(frame: &Nv12Frame) -> Result<(), PixelError> {
    if frame.width < 2 || frame.height < 2 {
        return Err(PixelError::InvalidFrame);
    }
    if frame.width % 2 != 0 || frame.height % 2 != 0 {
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
    if frame.width % 2 != 0 {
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
pub fn crop_affine_nv12(
    frame: &Nv12Frame,
    inv: &Affine2x3,
    spec: &TensorSpec,
    dst: &mut [f32],
) -> Result<(), PixelError> {
    validate_nv12(frame)?;
    validate_dst(spec, dst)?;
    validate_affine(inv)?;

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
            let x0 = (uc >> 16) as usize;
            let x1 = (x0 + 1).min(w - 1);
            let fx_i = (uc >> 8) & 0xFF;
            let ifx = 256 - fx_i;

            // SAFETY: `x0 < w`, `x1 < w`, rows fit inside the validated Y plane.
            // Bilinear sums stay below 2^31 (255 * 256 * 256 * 2 < 2^25).
            let (yv, cb, cr) = unsafe {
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
                let cr_top =
                    *uv_ptr.add(c00 + 1) as i32 * icfx + *uv_ptr.add(c01 + 1) as i32 * cfx_i;
                let cr_bot =
                    *uv_ptr.add(c10 + 1) as i32 * icfx + *uv_ptr.add(c11 + 1) as i32 * cfx_i;
                let cr = ((cr_top * icfy + cr_bot * cfy_i) >> 16) as f32;
                (yv, cb, cr)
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
    Ok(())
}

/// Crop + scale + colour-convert a packed YUY2 frame into a model input tensor in one pass.
pub fn crop_affine_yuy2(
    frame: &Yuy2Frame,
    inv: &Affine2x3,
    spec: &TensorSpec,
    dst: &mut [f32],
) -> Result<(), PixelError> {
    validate_yuy2(frame)?;
    validate_dst(spec, dst)?;
    validate_affine(inv)?;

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
            let x0 = (uc >> 16) as usize;
            let x1 = (x0 + 1).min(w - 1);
            let fx_i = (uc >> 8) & 0xFF;
            let ifx = 256 - fx_i;

            // SAFETY: validated stride/dimensions, clamped indices.
            let (yv, cb, cr) = unsafe {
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
                let cb_top =
                    *data_ptr.add(c00 + 1) as i32 * icfx + *data_ptr.add(c01 + 1) as i32 * cfx_i;
                let cb_bot =
                    *data_ptr.add(c10 + 1) as i32 * icfx + *data_ptr.add(c11 + 1) as i32 * cfx_i;
                let cb = ((cb_top * ify + cb_bot * fy_i) >> 16) as f32;
                let cr_top =
                    *data_ptr.add(c00 + 3) as i32 * icfx + *data_ptr.add(c01 + 3) as i32 * cfx_i;
                let cr_bot =
                    *data_ptr.add(c10 + 3) as i32 * icfx + *data_ptr.add(c11 + 3) as i32 * cfx_i;
                let cr = ((cr_top * ify + cr_bot * fy_i) >> 16) as f32;
                (yv, cb, cr)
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
    Ok(())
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
}

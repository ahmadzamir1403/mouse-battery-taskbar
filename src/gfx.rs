//! Clean, safe GDI+ 32-bit premultiplied ARGB canvas for UpdateLayeredWindow.

use std::ffi::c_void;
use std::ptr;

use crate::win32::*;

pub struct GdipGuard {
    token: usize,
}

impl GdipGuard {
    pub fn init() -> Self {
        let mut token = 0usize;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: ptr::null_mut(),
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        unsafe {
            GdiplusStartup(&mut token, &input, ptr::null_mut());
        }
        Self { token }
    }
}

impl Drop for GdipGuard {
    fn drop(&mut self) {
        if self.token != 0 {
            unsafe {
                GdiplusShutdown(self.token);
            }
        }
    }
}

#[inline]
pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

pub struct LayeredCanvas {
    pub width: i32,
    pub height: i32,
    screen_dc: HDC,
    mem_dc: HDC,
    hbmp: HBITMAP,
    old_obj: HGDIOBJ,
    pub g: *mut c_void,
}

impl LayeredCanvas {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // top-down 32-bit DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [0],
            };
            let mut bits: *mut c_void = ptr::null_mut();
            let hbmp = CreateDIBSection(
                screen_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                ptr::null_mut(),
                0,
            );
            if hbmp.is_null() {
                DeleteDC(mem_dc);
                ReleaseDC(ptr::null_mut(), screen_dc);
                return None;
            }
            let old_obj = SelectObject(mem_dc, hbmp);
            let mut g: *mut c_void = ptr::null_mut();
            GdipCreateFromHDC(mem_dc, &mut g);
            if g.is_null() {
                SelectObject(mem_dc, old_obj);
                DeleteObject(hbmp);
                DeleteDC(mem_dc);
                ReleaseDC(ptr::null_mut(), screen_dc);
                return None;
            }
            GdipSetSmoothingMode(g, 4); // SmoothingModeAntiAlias
            GdipSetPixelOffsetMode(g, 4); // PixelOffsetModeHighQuality
            GdipSetTextRenderingHint(g, 4); // TextRenderingHintAntiAliasGridFit
            GdipGraphicsClear(g, 0x0000_0000);

            Some(Self {
                width,
                height,
                screen_dc,
                mem_dc,
                hbmp,
                old_obj,
                g,
            })
        }
    }

    pub fn commit(&self, hwnd: HWND, dst_x: i32, dst_y: i32, global_alpha: u8) -> bool {
        unsafe {
            let pt_dst = POINT { x: dst_x, y: dst_y };
            let sz = SIZE {
                cx: self.width,
                cy: self.height,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER,
                BlendFlags: 0,
                SourceConstantAlpha: global_alpha,
                AlphaFormat: AC_SRC_ALPHA,
            };
            UpdateLayeredWindow(
                hwnd,
                self.screen_dc,
                &pt_dst,
                &sz,
                self.mem_dc,
                &pt_src,
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }

    fn make_rounded_path(&self, x: f32, y: f32, w: f32, h: f32, radius: f32) -> *mut c_void {
        unsafe {
            let mut path: *mut c_void = ptr::null_mut();
            GdipCreatePath(0, &mut path);
            let r = radius.min(w * 0.5).min(h * 0.5).max(0.5);
            let d = r * 2.0;
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
            path
        }
    }

    pub fn fill_rounded_rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: u32) {
        if w <= 0.1 || h <= 0.1 {
            return;
        }
        unsafe {
            let path = self.make_rounded_path(x, y, w, h, radius);
            let mut brush: *mut c_void = ptr::null_mut();
            GdipCreateSolidFill(color, &mut brush);
            if !brush.is_null() {
                GdipFillPath(self.g, brush, path);
                GdipDeleteBrush(brush);
            }
            GdipDeletePath(path);
        }
    }

    pub fn fill_rounded_rect_grad(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        c1: u32,
        c2: u32,
        vertical: bool,
    ) {
        if w <= 0.1 || h <= 0.1 {
            return;
        }
        unsafe {
            let path = self.make_rounded_path(x, y, w, h, radius);
            let p1 = PointF { x, y };
            let p2 = if vertical {
                PointF { x, y: y + h }
            } else {
                PointF { x: x + w, y }
            };
            let mut brush: *mut c_void = ptr::null_mut();
            GdipCreateLineBrush(&p1, &p2, c1, c2, 3, &mut brush); // WrapModeTileFlipXY
            if !brush.is_null() {
                GdipFillPath(self.g, brush, path);
                GdipDeleteBrush(brush);
            }
            GdipDeletePath(path);
        }
    }

    pub fn draw_rounded_rect(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: u32,
        stroke: f32,
    ) {
        if w <= 0.1 || h <= 0.1 {
            return;
        }
        unsafe {
            let path = self.make_rounded_path(x, y, w, h, radius);
            let mut pen: *mut c_void = ptr::null_mut();
            GdipCreatePen1(color, stroke, 2, &mut pen); // UnitPixel = 2
            if !pen.is_null() {
                GdipDrawPath(self.g, pen, path);
                GdipDeletePen(pen);
            }
            GdipDeletePath(path);
        }
    }

    pub fn fill_ellipse(&self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        unsafe {
            let mut brush: *mut c_void = ptr::null_mut();
            GdipCreateSolidFill(color, &mut brush);
            if !brush.is_null() {
                GdipFillEllipse(self.g, brush, x, y, w, h);
                GdipDeleteBrush(brush);
            }
        }
    }

    pub fn draw_line(&self, x1: f32, y1: f32, x2: f32, y2: f32, color: u32, width: f32) {
        unsafe {
            let mut pen: *mut c_void = ptr::null_mut();
            GdipCreatePen1(color, width, 2, &mut pen);
            if !pen.is_null() {
                GdipSetPenStartCap(pen, 2); // LineCapRound
                GdipSetPenEndCap(pen, 2);
                GdipDrawLine(self.g, pen, x1, y1, x2, y2);
                GdipDeletePen(pen);
            }
        }
    }

    pub fn draw_polyline(&self, points: &[PointF], color: u32, width: f32) {
        if points.len() < 2 {
            return;
        }
        unsafe {
            let mut pen: *mut c_void = ptr::null_mut();
            GdipCreatePen1(color, width, 2, &mut pen);
            if !pen.is_null() {
                GdipSetPenLineJoin(pen, 2); // Round
                GdipSetPenStartCap(pen, 2);
                GdipSetPenEndCap(pen, 2);
                GdipDrawLines(self.g, pen, points.as_ptr(), points.len() as i32);
                GdipDeletePen(pen);
            }
        }
    }

    pub fn fill_polygon_grad(
        &self,
        points: &[PointF],
        y_top: f32,
        y_bottom: f32,
        c_top: u32,
        c_bottom: u32,
    ) {
        if points.len() < 3 {
            return;
        }
        unsafe {
            let p1 = PointF { x: 0.0, y: y_top };
            let p2 = PointF {
                x: 0.0,
                y: y_bottom.max(y_top + 1.0),
            };
            let mut brush: *mut c_void = ptr::null_mut();
            GdipCreateLineBrush(&p1, &p2, c_top, c_bottom, 3, &mut brush);
            if !brush.is_null() {
                GdipFillPolygon(self.g, brush, points.as_ptr(), points.len() as i32, 0);
                GdipDeleteBrush(brush);
            }
        }
    }

    /// align: 0 = Near (left), 1 = Center, 2 = Far (right)
    pub fn draw_text(
        &self,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        font_name: &str,
        px_size: f32,
        bold: bool,
        color: u32,
        h_align: i32,
    ) {
        unsafe {
            let mut fam: *mut c_void = ptr::null_mut();
            let wn = wide(font_name);
            if GdipCreateFontFamilyFromName(wn.as_ptr(), ptr::null_mut(), &mut fam) != 0
                || fam.is_null()
            {
                let fb = wide("Segoe UI");
                GdipCreateFontFamilyFromName(fb.as_ptr(), ptr::null_mut(), &mut fam);
            }
            if fam.is_null() {
                return;
            }
            let mut font: *mut c_void = ptr::null_mut();
            let style = if bold { 1 } else { 0 };
            GdipCreateFont(fam, px_size, style, 2, &mut font); // UnitPixel = 2

            let mut fmt: *mut c_void = ptr::null_mut();
            GdipCreateStringFormat(0x1000, 0, &mut fmt); // NoWrap
            GdipSetStringFormatAlign(fmt, h_align);
            GdipSetStringFormatLineAlign(fmt, 1); // Center vertically

            let mut brush: *mut c_void = ptr::null_mut();
            GdipCreateSolidFill(color, &mut brush);

            if !font.is_null() && !fmt.is_null() && !brush.is_null() {
                let wt = wide(text);
                let rect = RectF {
                    x,
                    y,
                    width: w,
                    height: h,
                };
                GdipDrawString(
                    self.g,
                    wt.as_ptr(),
                    (wt.len() - 1) as i32,
                    font,
                    &rect,
                    fmt,
                    brush,
                );
            }

            if !brush.is_null() {
                GdipDeleteBrush(brush);
            }
            if !fmt.is_null() {
                GdipDeleteStringFormat(fmt);
            }
            if !font.is_null() {
                GdipDeleteFont(font);
            }
            GdipDeleteFontFamily(fam);
        }
    }

    pub fn draw_mouse_glyph(&self, x: f32, y: f32, w: f32, h: f32, color: u32, stroke: f32) {
        self.draw_rounded_rect(x, y, w, h, w * 0.48, color, stroke);
        self.draw_line(
            x + w * 0.5,
            y + h * 0.22,
            x + w * 0.5,
            y + h * 0.46,
            color,
            stroke,
        );
    }

    #[allow(dead_code)]
    pub fn draw_lightning_bolt(&self, cx: f32, cy: f32, scale: f32, fill: u32, outline: u32) {
        let pts = [
            PointF {
                x: cx + 0.9 * scale,
                y: cy - 4.4 * scale,
            },
            PointF {
                x: cx - 2.7 * scale,
                y: cy + 0.5 * scale,
            },
            PointF {
                x: cx - 0.1 * scale,
                y: cy + 0.5 * scale,
            },
            PointF {
                x: cx - 0.9 * scale,
                y: cy + 4.4 * scale,
            },
            PointF {
                x: cx + 2.7 * scale,
                y: cy - 0.5 * scale,
            },
            PointF {
                x: cx + 0.1 * scale,
                y: cy - 0.5 * scale,
            },
        ];
        unsafe {
            let mut pen: *mut c_void = ptr::null_mut();
            GdipCreatePen1(outline, 1.5 * scale, 2, &mut pen);
            if !pen.is_null() {
                GdipSetPenLineJoin(pen, 2); // Round
                GdipDrawPolygon(self.g, pen, pts.as_ptr(), pts.len() as i32);
                GdipDeletePen(pen);
            }
            let mut brush: *mut c_void = ptr::null_mut();
            GdipCreateSolidFill(fill, &mut brush);
            if !brush.is_null() {
                GdipFillPolygon(self.g, brush, pts.as_ptr(), pts.len() as i32, 0);
                GdipDeleteBrush(brush);
            }
        }
    }

    #[allow(dead_code)]
    pub fn draw_battery_icon(
        &self,
        x: f32,
        y: f32,
        bw: f32,
        bh: f32,
        scale: f32,
        pct: i32,
        charging: bool,
        frame_color: u32,
        fill_c1: u32,
        fill_c2: u32,
        is_light_bg: bool,
    ) {
        let stroke = (1.35 * scale).max(1.2);
        self.draw_rounded_rect(x, y, bw, bh, 2.5 * scale, frame_color, stroke);

        // Positive terminal nub
        let nub_w = 2.0 * scale;
        let nub_h = bh * 0.44;
        self.fill_rounded_rect(
            x + bw + 1.2 * scale,
            y + (bh - nub_h) * 0.5,
            nub_w,
            nub_h,
            0.9 * scale,
            frame_color,
        );

        // Smooth inner gradient charge fill
        if pct > 0 {
            let pad = 2.2 * scale;
            let max_w = (bw - pad * 2.0).max(1.0);
            let fw = (max_w * (pct.clamp(0, 100) as f32 / 100.0)).max(2.0 * scale);
            self.fill_rounded_rect_grad(
                x + pad,
                y + pad,
                fw,
                (bh - pad * 2.0).max(1.0),
                1.2 * scale,
                fill_c1,
                fill_c2,
                false,
            );
        }

        if charging {
            let outline = if is_light_bg {
                argb(230, 250, 250, 252)
            } else {
                argb(230, 18, 20, 24)
            };
            self.draw_lightning_bolt(
                x + bw * 0.5,
                y + bh * 0.5,
                scale,
                argb(255, 255, 255, 255),
                outline,
            );
        }
    }
}

impl Drop for LayeredCanvas {
    fn drop(&mut self) {
        unsafe {
            if !self.g.is_null() {
                GdipDeleteGraphics(self.g);
            }
            if !self.old_obj.is_null() {
                SelectObject(self.mem_dc, self.old_obj);
            }
            if !self.hbmp.is_null() {
                DeleteObject(self.hbmp);
            }
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
            }
            if !self.screen_dc.is_null() {
                ReleaseDC(ptr::null_mut(), self.screen_dc);
            }
        }
    }
}

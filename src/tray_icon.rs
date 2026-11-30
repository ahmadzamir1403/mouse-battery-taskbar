//! Crisp dynamic Windows 11 system tray HICON renderer.
//! Renders pixel-aligned 16x16 icons at 100% DPI (zero blurriness) and high-DPI
//! GDI+ vector icons at >= 24x24, with an optional dark glass pill backdrop so the
//! indicator stays razor-sharp even on a 100% clear/transparent taskbar over
//! bright or busy windows.

use std::ffi::c_void;
use std::ptr;

use crate::gfx::argb;
use crate::win32::*;

/// 0 = Bold % digits + bottom battery charge bar (default, super legible)
/// 1 = Clean horizontal battery silhouette matching Ethernet/Volume icons
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum TrayIconStyle {
    NumberAndBar = 0,
    BatteryIcon = 1,
}

impl TrayIconStyle {
    pub fn from_i32(v: i32) -> Self {
        if v == 1 {
            Self::BatteryIcon
        } else {
            Self::NumberAndBar
        }
    }
}

pub fn create_battery_hicon(
    pct: i32,
    charging: bool,
    awake: bool,
    color_coded: bool,
    is_light_taskbar: bool,
    clear_backdrop: bool,
    style: TrayIconStyle,
) -> HICON {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);

    if size <= 18 {
        create_pixel_crisp_16(
            pct,
            charging,
            awake,
            color_coded,
            is_light_taskbar,
            clear_backdrop,
            style,
        )
    } else {
        create_hidpi_hicon_dib(
            size,
            pct,
            charging,
            awake,
            color_coded,
            is_light_taskbar,
            clear_backdrop,
            style,
        )
    }
}

fn fill_rgb(pct: i32, charging: bool, color_coded: bool, is_light: bool) -> (u8, u8, u8) {
    if charging {
        (52, 232, 138)
    } else if pct >= 0 && color_coded {
        if pct <= 20 {
            (252, 102, 102)
        } else if pct <= 45 {
            (252, 194, 42)
        } else {
            (52, 222, 156)
        }
    } else if pct >= 0 && pct <= 15 {
        (252, 102, 102)
    } else if is_light {
        (28, 30, 36)
    } else {
        (248, 250, 252)
    }
}

/// 5x7 crisp bitmap font for 0..9 and '-' (each row is 5 bits, MSB on left)
const GLYPH_5X7: [[u8; 7]; 11] = [
    [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110], // 0
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110], // 1
    [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111], // 2
    [0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110], // 3
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010], // 4
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110], // 5
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110], // 6
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000], // 7
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110], // 8
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100], // 9
    [0b00000, 0b00000, 0b00000, 0b01110, 0b00000, 0b00000, 0b00000], // -
];

/// Compact 4x7 '0' for "100"
const GLYPH_0_4X7: [u8; 7] = [
    0b0110, 0b1001, 0b1001, 0b1001, 0b1001, 0b1001, 0b0110,
];

fn set_px(pixels: &mut [u32], size: i32, x: i32, y: i32, col: u32) {
    if x >= 0 && x < size && y >= 0 && y < size {
        pixels[(y * size + x) as usize] = col;
    }
}

fn blend_px(pixels: &mut [u32], size: i32, x: i32, y: i32, col: u32) {
    if x < 0 || x >= size || y < 0 || y >= size {
        return;
    }
    let idx = (y * size + x) as usize;
    let dst = pixels[idx];
    let sa = (col >> 24) & 0xFF;
    if sa == 255 || (dst >> 24) == 0 {
        pixels[idx] = col;
        return;
    }
    if sa == 0 {
        return;
    }
    let da = (dst >> 24) & 0xFF;
    let inv = 255 - sa;
    let oa = (sa + (da * inv) / 255).min(255);
    let blend_c = |sc: u32, dc: u32| -> u32 { (sc * sa + dc * inv) / 255 };
    let r = blend_c((col >> 16) & 0xFF, (dst >> 16) & 0xFF);
    let g = blend_c((col >> 8) & 0xFF, (dst >> 8) & 0xFF);
    let b = blend_c(col & 0xFF, dst & 0xFF);
    pixels[idx] = (oa << 24) | (r << 16) | (g << 8) | b;
}

fn draw_dark_glass_pill_16(pixels: &mut [u32], size: i32, charging: bool) {
    let fill = argb(226, 15, 18, 24);
    let rim = if charging {
        argb(245, 42, 224, 134) // Vivid emerald charging border
    } else {
        argb(228, 48, 52, 64)
    };
    let corner_aa = if charging {
        argb(165, 32, 170, 102)
    } else {
        argb(145, 22, 24, 32)
    };

    for y in 0..size {
        for x in 0..size {
            let corner_dist = (x == 0 || x == size - 1) as i32 + (y == 0 || y == size - 1) as i32;
            let near_corner = ((x == 0 || x == size - 1) && (y == 1 || y == size - 2))
                || ((y == 0 || y == size - 1) && (x == 1 || x == size - 2));
            if corner_dist == 2 {
                continue;
            }
            if near_corner {
                set_px(pixels, size, x, y, corner_aa);
            } else if x == 0 || x == size - 1 || y == 0 || y == size - 1 {
                set_px(pixels, size, x, y, rim);
            } else {
                set_px(pixels, size, x, y, fill);
            }
        }
    }
}

/// Crisp 5px-tall golden lightning bolt for 16x16 tray icon charging indicator
fn draw_mini_bolt_16(pixels: &mut [u32], size: i32, ox: i32, oy: i32) {
    let gold = argb(255, 253, 224, 71); // #FDE047 bright electric gold
    let dark = argb(210, 12, 14, 18);
    // Subtle dark halo behind bolt for contrast
    for (dx, dy) in [
        (1, 0), (2, 0), (3, 0),
        (0, 1), (1, 1), (2, 1),
        (0, 2), (1, 2), (2, 2), (3, 2),
        (1, 3), (2, 3), (3, 3),
        (0, 4), (1, 4), (2, 4),
    ] {
        blend_px(pixels, size, ox + dx, oy + dy, dark);
    }
    // Crisp Z-shaped lightning bolt pixels
    for (dx, dy) in [
        (2, 0),
        (1, 1),
        (1, 2), (2, 2),
        (2, 3),
        (1, 4),
    ] {
        set_px(pixels, size, ox + dx, oy + dy, gold);
    }
}

fn draw_glyph_5x7(
    pixels: &mut [u32],
    size: i32,
    x0: i32,
    y0: i32,
    idx: usize,
    fg: u32,
    shadow: u32,
) {
    let g = GLYPH_5X7[idx.min(10)];
    if (shadow >> 24) > 0 {
        for (row, &bits) in g.iter().enumerate() {
            for col in 0..5 {
                if (bits & (1 << (4 - col))) != 0 {
                    blend_px(pixels, size, x0 + col + 1, y0 + row as i32 + 1, shadow);
                }
            }
        }
    }
    for (row, &bits) in g.iter().enumerate() {
        for col in 0..5 {
            if (bits & (1 << (4 - col))) != 0 {
                set_px(pixels, size, x0 + col, y0 + row as i32, fg);
            }
        }
    }
}

fn create_pixel_crisp_16(
    pct: i32,
    charging: bool,
    awake: bool,
    color_coded: bool,
    is_light: bool,
    clear_backdrop: bool,
    style: TrayIconStyle,
) -> HICON {
    let size = 16i32;
    let mut px = vec![0u32; (size * size) as usize];

    if clear_backdrop {
        draw_dark_glass_pill_16(&mut px, size, charging);
    }

    // When dark glass pill backdrop is enabled, always use crisp bright white foreground!
    let effective_light = is_light && !clear_backdrop;
    let sleeping = pct >= 0 && !awake && !charging;
    let fg_a: u8 = if sleeping { 215 } else { 255 };
    let fg = if effective_light {
        argb(fg_a, 24, 26, 32)
    } else {
        argb(fg_a, 255, 255, 255)
    };
    let shadow = if clear_backdrop {
        0 // Dark glass backdrop already gives crisp contrast without cluttering 16x16
    } else if effective_light {
        argb(65, 255, 255, 255)
    } else {
        argb(145, 0, 0, 0)
    };
    let (fr, fg_c, fb) = fill_rgb(pct, charging, color_coded, effective_light);
    let fill = argb(fg_a, fr, fg_c, fb);

    match style {
        TrayIconStyle::NumberAndBar => {
            let num_col = if charging {
                argb(255, 255, 255, 255) // Crisp white digits pop sharply against emerald charging rim & gold bolt
            } else if pct >= 0 && pct <= 15 {
                argb(255, 255, 128, 128)
            } else {
                fg
            };

            let ty = if clear_backdrop { 2 } else { 1 };
            if pct < 0 {
                draw_glyph_5x7(&mut px, size, 2, ty, 10, num_col, shadow);
                draw_glyph_5x7(&mut px, size, 9, ty, 10, num_col, shadow);
            } else if pct >= 100 {
                for r in 0..7 {
                    set_px(&mut px, size, 2, ty + r, num_col);
                }
                set_px(&mut px, size, 1, ty + 1, num_col);
                for ox in [5, 10] {
                    for (r, &bits) in GLYPH_0_4X7.iter().enumerate() {
                        for c in 0..4 {
                            if (bits & (1 << (3 - c))) != 0 {
                                set_px(&mut px, size, ox + c, ty + r as i32, num_col);
                            }
                        }
                    }
                }
            } else if pct < 10 {
                draw_glyph_5x7(&mut px, size, 5, ty, pct as usize, num_col, shadow);
            } else {
                let tens = (pct / 10) as usize;
                let ones = (pct % 10) as usize;
                draw_glyph_5x7(&mut px, size, 2, ty, tens, num_col, shadow);
                draw_glyph_5x7(&mut px, size, 9, ty, ones, num_col, shadow);
            }

            // Bottom charge bar (+ bright golden lightning bolt on right when charging!)
            let (bx0, bx1, by0, by1) = if charging {
                if clear_backdrop {
                    (2, 10, 11, 14) // Leave clean slot x=11..14 for crisp golden bolt
                } else {
                    (1, 10, 11, 14)
                }
            } else if clear_backdrop {
                (2, 14, 11, 14)
            } else {
                (1, 15, 11, 14)
            };
            let track = if clear_backdrop {
                argb(255, 50, 54, 68)
            } else if effective_light {
                argb(95, 0, 0, 0)
            } else {
                argb(115, 255, 255, 255)
            };
            for x in bx0..bx1 {
                for y in by0..by1 {
                    set_px(&mut px, size, x, y, track);
                }
            }
            if pct > 0 {
                let bar_w = bx1 - bx0;
                let fw = ((bar_w as f32 * (pct.clamp(0, 100) as f32 / 100.0)).round() as i32)
                    .clamp(2, bar_w);
                for x in bx0..(bx0 + fw) {
                    for y in by0..by1 {
                        set_px(&mut px, size, x, y, fill);
                    }
                }
            }
            if charging {
                draw_mini_bolt_16(&mut px, size, 11, 10);
            }
        }
        TrayIconStyle::BatteryIcon => {
            if clear_backdrop {
                // Inset cleanly inside the 16x16 dark glass pill: body x=2..12, y=4..11; nub x=13, y=6..9
                for x in 3..12 {
                    set_px(&mut px, size, x, 4, fg);
                    set_px(&mut px, size, x, 11, fg);
                }
                for y in 5..11 {
                    set_px(&mut px, size, 2, y, fg);
                    set_px(&mut px, size, 12, y, fg);
                }
                for y in 6..10 {
                    set_px(&mut px, size, 13, y, fg);
                }
                if pct > 0 {
                    let fw = ((7.0 * (pct.clamp(0, 100) as f32 / 100.0)).round() as i32).clamp(1, 7);
                    for x in 4..(4 + fw) {
                        for y in 6..10 {
                            set_px(&mut px, size, x, y, fill);
                        }
                    }
                }
                if charging {
                    draw_mini_bolt_16(&mut px, size, 5, 5);
                }
            } else {
                // Full 14x10 battery silhouette
                for x in 1..13 {
                    set_px(&mut px, size, x, 3, fg);
                    set_px(&mut px, size, x, 12, fg);
                }
                for y in 4..12 {
                    set_px(&mut px, size, 0, y, fg);
                    set_px(&mut px, size, 13, y, fg);
                }
                for y in 6..10 {
                    set_px(&mut px, size, 14, y, fg);
                    set_px(&mut px, size, 15, y, fg);
                }
                if pct > 0 {
                    let fw =
                        ((10.0 * (pct.clamp(0, 100) as f32 / 100.0)).round() as i32).clamp(1, 10);
                    for x in 2..(2 + fw) {
                        for y in 5..11 {
                            set_px(&mut px, size, x, y, fill);
                        }
                    }
                }
                if charging {
                    let bolt = argb(255, 255, 255, 255);
                    for (bx, by) in [
                        (7, 4),
                        (6, 5),
                        (5, 6),
                        (6, 7),
                        (7, 7),
                        (8, 7),
                        (7, 8),
                        (6, 9),
                        (5, 10),
                    ] {
                        set_px(&mut px, size, bx, by, bolt);
                    }
                }
            }
        }
    }

    hicon_from_argb_pixels(size, &px)
}

#[allow(clippy::too_many_arguments)]
fn create_hidpi_hicon_dib(
    size: i32,
    pct: i32,
    charging: bool,
    awake: bool,
    color_coded: bool,
    is_light: bool,
    clear_backdrop: bool,
    style: TrayIconStyle,
) -> HICON {
    unsafe {
        let screen_dc = GetDC(ptr::null_mut());
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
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
        let hbm_color =
            CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
        let old = SelectObject(mem_dc, hbm_color);

        let mut g: *mut c_void = ptr::null_mut();
        GdipCreateFromHDC(mem_dc, &mut g);
        if !g.is_null() {
            GdipSetSmoothingMode(g, 4);
            GdipSetPixelOffsetMode(g, 4);
            GdipSetTextRenderingHint(g, 4);
            GdipGraphicsClear(g, 0);
            let s = size as f32 / 16.0;

            if clear_backdrop {
                let mut bp: *mut c_void = ptr::null_mut();
                GdipCreatePath(0, &mut bp);
                let r = 3.2 * s;
                let d = r * 2.0;
                let (bx, by, bw, bh) = (0.5 * s, 0.5 * s, (size as f32) - 1.0 * s, (size as f32) - 1.0 * s);
                GdipAddPathArc(bp, bx, by, d, d, 180.0, 90.0);
                GdipAddPathArc(bp, bx + bw - d, by, d, d, 270.0, 90.0);
                GdipAddPathArc(bp, bx + bw - d, by + bh - d, d, d, 0.0, 90.0);
                GdipAddPathArc(bp, bx, by + bh - d, d, d, 90.0, 90.0);
                GdipClosePathFigure(bp);
                let mut br_bg: *mut c_void = ptr::null_mut();
                GdipCreateSolidFill(argb(222, 16, 18, 24), &mut br_bg);
                GdipFillPath(g, br_bg, bp);
                let mut pen_rim: *mut c_void = ptr::null_mut();
                let rim_col = if charging {
                    argb(245, 42, 224, 134)
                } else {
                    argb(90, 255, 255, 255)
                };
                GdipCreatePen1(rim_col, (1.0 * s).max(1.0), 2, &mut pen_rim);
                GdipDrawPath(g, pen_rim, bp);
                GdipDeletePen(pen_rim);
                GdipDeleteBrush(br_bg);
                GdipDeletePath(bp);
            }

            let effective_light = is_light && !clear_backdrop;
            let sleeping = pct >= 0 && !awake && !charging;
            let fg_a: u8 = if sleeping { 215 } else { 255 };
            let fg = if effective_light {
                argb(fg_a, 24, 26, 32)
            } else {
                argb(fg_a, 255, 255, 255)
            };
            let (fr, fg_c, fb) = fill_rgb(pct, charging, color_coded, effective_light);
            let fill = argb(fg_a, fr, fg_c, fb);

            let mut br_fill: *mut c_void = ptr::null_mut();
            GdipCreateSolidFill(fill, &mut br_fill);
            let mut pen_fg: *mut c_void = ptr::null_mut();
            GdipCreatePen1(fg, (1.25 * s).max(1.2), 2, &mut pen_fg);

            if style == TrayIconStyle::BatteryIcon {
                let inset = if clear_backdrop { 1.4 * s } else { 0.4 * s };
                let (x, y, bw, bh, r) = (
                    inset + 0.4 * s,
                    3.6 * s,
                    12.6 * s - inset * 1.3,
                    8.8 * s,
                    1.8 * s,
                );
                let d = r * 2.0;
                let mut path: *mut c_void = ptr::null_mut();
                GdipCreatePath(0, &mut path);
                GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
                GdipAddPathArc(path, x + bw - d, y, d, d, 270.0, 90.0);
                GdipAddPathArc(path, x + bw - d, y + bh - d, d, d, 0.0, 90.0);
                GdipAddPathArc(path, x, y + bh - d, d, d, 90.0, 90.0);
                GdipClosePathFigure(path);
                GdipDrawPath(g, pen_fg, path);
                GdipDeletePath(path);

                let mut br_fg: *mut c_void = ptr::null_mut();
                GdipCreateSolidFill(fg, &mut br_fg);
                let mut nub: *mut c_void = ptr::null_mut();
                GdipCreatePath(0, &mut nub);
                let (nx, ny, nw, nh) = (x + bw + 0.9 * s, y + bh * 0.28, 1.6 * s, bh * 0.44);
                GdipAddPathArc(nub, nx, ny, nw, nw, 270.0, 180.0);
                GdipAddPathArc(nub, nx, ny + nh - nw, nw, nw, 0.0, 180.0);
                GdipClosePathFigure(nub);
                GdipFillPath(g, br_fg, nub);
                GdipDeletePath(nub);
                GdipDeleteBrush(br_fg);

                if pct > 0 {
                    let pad = 1.9 * s;
                    let fw =
                        ((bw - pad * 2.0) * (pct.clamp(0, 100) as f32 / 100.0)).max(2.0 * s);
                    let mut fp: *mut c_void = ptr::null_mut();
                    GdipCreatePath(0, &mut fp);
                    let frad = 0.9 * s;
                    GdipAddPathArc(fp, x + pad, y + pad, frad * 2.0, frad * 2.0, 180.0, 90.0);
                    GdipAddPathArc(fp, x + pad + fw - frad * 2.0, y + pad, frad * 2.0, frad * 2.0, 270.0, 90.0);
                    GdipAddPathArc(fp, x + pad + fw - frad * 2.0, y + bh - pad - frad * 2.0, frad * 2.0, frad * 2.0, 0.0, 90.0);
                    GdipAddPathArc(fp, x + pad, y + bh - pad - frad * 2.0, frad * 2.0, frad * 2.0, 90.0, 90.0);
                    GdipClosePathFigure(fp);
                    GdipFillPath(g, br_fill, fp);
                    GdipDeletePath(fp);
                }
            } else {
                let mut fam: *mut c_void = ptr::null_mut();
                let wf = wide("Segoe UI Semibold");
                GdipCreateFontFamilyFromName(wf.as_ptr(), ptr::null_mut(), &mut fam);
                if !fam.is_null() {
                    let mut font: *mut c_void = ptr::null_mut();
                    let fsz = if pct >= 100 { 7.8 * s } else { 9.8 * s };
                    GdipCreateFont(fam, fsz, 1, 2, &mut font);
                    let mut fmt: *mut c_void = ptr::null_mut();
                    GdipCreateStringFormat(0x1000, 0, &mut fmt);
                    GdipSetStringFormatAlign(fmt, 1);
                    GdipSetStringFormatLineAlign(fmt, 1);
                    let mut br_txt: *mut c_void = ptr::null_mut();
                    let tcol = if charging {
                        argb(255, 110, 248, 172)
                    } else {
                        fg
                    };
                    GdipCreateSolidFill(tcol, &mut br_txt);
                    let txt = if pct >= 0 {
                        format!("{}", pct)
                    } else {
                        "--".to_string()
                    };
                    let wt = wide(&txt);
                    let rect = RectF {
                        x: 0.0,
                        y: 0.6 * s,
                        width: size as f32,
                        height: 10.6 * s,
                    };
                    GdipDrawString(
                        g,
                        wt.as_ptr(),
                        (wt.len() - 1) as i32,
                        font,
                        &rect,
                        fmt,
                        br_txt,
                    );
                    GdipDeleteBrush(br_txt);
                    GdipDeleteStringFormat(fmt);
                    GdipDeleteFont(font);
                    GdipDeleteFontFamily(fam);
                }
                let mut br_tr: *mut c_void = ptr::null_mut();
                GdipCreateSolidFill(
                    if clear_backdrop {
                        argb(255, 50, 54, 68)
                    } else if effective_light {
                        argb(65, 0, 0, 0)
                    } else {
                        argb(95, 255, 255, 255)
                    },
                    &mut br_tr,
                );
                let (tx, ty, tw, th) = if charging {
                    (2.0 * s, 11.4 * s, 8.2 * s, 2.6 * s)
                } else if clear_backdrop {
                    (2.0 * s, 11.4 * s, 12.0 * s, 2.6 * s)
                } else {
                    (1.0 * s, 11.5 * s, 14.0 * s, 2.8 * s)
                };
                let mut tp: *mut c_void = ptr::null_mut();
                GdipCreatePath(0, &mut tp);
                GdipAddPathArc(tp, tx, ty, th, th, 90.0, 180.0);
                GdipAddPathArc(tp, tx + tw - th, ty, th, th, 270.0, 180.0);
                GdipClosePathFigure(tp);
                GdipFillPath(g, br_tr, tp);
                GdipDeletePath(tp);
                GdipDeleteBrush(br_tr);

                if pct > 0 {
                    let fw = (tw * (pct.clamp(0, 100) as f32 / 100.0)).max(th);
                    let mut fp: *mut c_void = ptr::null_mut();
                    GdipCreatePath(0, &mut fp);
                    GdipAddPathArc(fp, tx, ty, th, th, 90.0, 180.0);
                    GdipAddPathArc(fp, tx + fw - th, ty, th, th, 270.0, 180.0);
                    GdipClosePathFigure(fp);
                    GdipFillPath(g, br_fill, fp);
                    GdipDeletePath(fp);
                }

                if charging {
                    let cx = 12.6 * s;
                    let cy = 12.5 * s;
                    let bolt = [
                        PointF { x: cx + 0.5 * s, y: cy - 2.3 * s },
                        PointF { x: cx - 1.5 * s, y: cy + 0.3 * s },
                        PointF { x: cx - 0.1 * s, y: cy + 0.3 * s },
                        PointF { x: cx - 0.6 * s, y: cy + 2.3 * s },
                        PointF { x: cx + 1.5 * s, y: cy - 0.3 * s },
                        PointF { x: cx + 0.1 * s, y: cy - 0.3 * s },
                    ];
                    let mut br_bolt: *mut c_void = ptr::null_mut();
                    GdipCreateSolidFill(argb(255, 253, 224, 71), &mut br_bolt);
                    GdipFillPolygon(g, br_bolt, bolt.as_ptr(), bolt.len() as i32, 0);
                    GdipDeleteBrush(br_bolt);
                }
            }

            GdipDeletePen(pen_fg);
            GdipDeleteBrush(br_fill);
            GdipDeleteGraphics(g);
        }

        SelectObject(mem_dc, old);
        DeleteDC(mem_dc);

        let mut mask_bits: *mut c_void = ptr::null_mut();
        let hbm_mask =
            CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut mask_bits, ptr::null_mut(), 0);
        ReleaseDC(ptr::null_mut(), screen_dc);

        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&ii);
        DeleteObject(hbm_color);
        DeleteObject(hbm_mask);
        hicon
    }
}

fn hicon_from_argb_pixels(size: i32, pixels: &[u32]) -> HICON {
    unsafe {
        let screen_dc = GetDC(ptr::null_mut());
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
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
        let mut color_bits: *mut c_void = ptr::null_mut();
        let hbm_color = CreateDIBSection(
            screen_dc,
            &bmi,
            DIB_RGB_COLORS,
            &mut color_bits,
            ptr::null_mut(),
            0,
        );
        if !color_bits.is_null() {
            ptr::copy_nonoverlapping(pixels.as_ptr(), color_bits as *mut u32, pixels.len());
        }
        let mut mask_bits: *mut c_void = ptr::null_mut();
        let hbm_mask = CreateDIBSection(
            screen_dc,
            &bmi,
            DIB_RGB_COLORS,
            &mut mask_bits,
            ptr::null_mut(),
            0,
        );
        ReleaseDC(ptr::null_mut(), screen_dc);

        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&ii);
        DeleteObject(hbm_color);
        DeleteObject(hbm_mask);
        hicon
    }
}

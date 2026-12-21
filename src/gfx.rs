//! Disegno: Direct3D11 + Direct2D su una swapchain DirectComposition (alpha premoltiplicata).
//! Si disegna solo quando qualcosa cambia o durante un'animazione.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::core::*;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rc {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rc {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rc { x, y, w, h }
    }
    pub fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Rc {
        Rc::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Col(pub f32, pub f32, pub f32, pub f32);

impl Col {
    pub const WHITE: Col = Col(1.0, 1.0, 1.0, 1.0);
    pub const fn a(self, a: f32) -> Col {
        Col(self.0, self.1, self.2, self.3 * a)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Al {
    L,
    C,
    R,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum Font {
    Text,
    Icon,
}

pub struct Gfx {
    /// dispositivo Direct3D (condiviso fra le finestre del thread): serve al vetro
    pub d3d: ID3D11Device,
    dxgi: IDXGIDevice,
    factory: IDXGIFactory2,
    /// strato del vetro, sotto il disegno: swapchain sua, vista Direct3D, misure, visual di base.
    /// Si fa alla prima volta che serve; così quando cambia solo lo sfondo dietro si ridisegna
    /// solo il vetro (sulla scheda video) e il resto resta com'è.
    glass_layer: RefCell<Option<(IDXGISwapChain1, ID3D11RenderTargetView, u32, u32, IDCompositionVisual2)>>,
    pub d2d: ID2D1Factory1,
    pub dc: ID2D1DeviceContext,
    pub swap: IDXGISwapChain1,
    pub dwrite: IDWriteFactory,
    pub dcomp: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    pub root: IDCompositionVisual2,
    brush: ID2D1SolidColorBrush,
    pub scale: f32,
    icon_family: HSTRING,
    formats: RefCell<HashMap<(u32, i32, Font, u64), IDWriteTextFormat>>,
    /// carattere solo per questa finestra (anteprime nelle Impostazioni)
    family_over: RefCell<Option<String>>,
    icons: RefCell<HashMap<crate::svg::Ic, ID2D1PathGeometry1>>,
    /// ingrandimento di tutto il disegno (animazione "zoom" dell'isola): scala, spostamento x, y
    zoom: std::cell::Cell<(f32, f32, f32)>,
    /// logo di ClaylandUI, caricato alla prima volta che serve
    logo: RefCell<Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>>,
}

/// Dispositivo grafico unico per tutte le finestre del thread (isola, dock, anteprime, disegno).
/// Ogni dispositivo Direct3D costa al driver (NVIDIA: ~25 thread e decine di MB): uno solo basta.
#[derive(Clone)]
struct Shared {
    d3d: ID3D11Device,
    dxgi: IDXGIDevice,
    factory: IDXGIFactory2,
    d2d: ID2D1Factory1,
    d2d_dev: ID2D1Device,
}

thread_local! {
    static SHARED: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

impl Shared {
    unsafe fn create() -> Result<Shared> {
        let mut d3d: Option<ID3D11Device> = None;
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        let hw = D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None);
        if hw.is_err() {
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None)?;
        }
        let d3d = d3d.ok_or_else(|| Error::from(E_FAIL))?;
        let dxgi: IDXGIDevice = d3d.cast()?;
        let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
        let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2d_dev = d2d.CreateDevice(&dxgi)?;
        Ok(Shared { d3d, dxgi, factory, d2d, d2d_dev })
    }

    /// Quello del thread; se il driver l'ha perso (aggiornamento, reset della scheda) se ne fa uno nuovo.
    fn get() -> Result<Shared> {
        SHARED.with(|cell| {
            let mut slot = cell.borrow_mut();
            if let Some(s) = slot.as_ref() {
                if unsafe { s.d3d.GetDeviceRemovedReason() }.is_ok() {
                    return Ok(s.clone());
                }
            }
            *slot = None;
            let s = unsafe { Shared::create()? };
            *slot = Some(s.clone());
            Ok(s)
        })
    }
}

impl Gfx {
    pub fn new(hwnd: HWND, w: u32, h: u32, scale: f32) -> Result<Gfx> {
        unsafe {
            let Shared { d3d, dxgi, factory, d2d, d2d_dev } = Shared::get()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swap = factory.CreateSwapChainForComposition(&dxgi, &desc, None)?;
            let dc = d2d_dev.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let surface: IDXGISurface = swap.GetBuffer(0)?;
            let dpi = 96.0 * scale;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: ManuallyDrop::new(None),
            };
            let bmp = dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            dc.SetTarget(&bmp);
            dc.SetDpi(dpi, dpi);
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let dcomp: IDCompositionDesktopDevice = DCompositionCreateDevice2(&d2d_dev)?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let root = dcomp.CreateVisual()?;
            root.SetContent(&swap)?;
            target.SetRoot(&root)?;
            dcomp.Commit()?;

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let icon_family = pick_icon_font(&dwrite);
            let brush = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;

            Ok(Gfx {
                d3d,
                dxgi: dxgi.clone(),
                factory: factory.clone(),
                glass_layer: RefCell::new(None),
                d2d,
                dc,
                swap,
                dwrite,
                dcomp,
                _target: target,
                root,
                brush,
                scale,
                icon_family,
                formats: RefCell::new(HashMap::new()),
                family_over: RefCell::new(None),
                icons: RefCell::new(HashMap::new()),
                logo: RefCell::new(None),
                zoom: std::cell::Cell::new((1.0, 0.0, 0.0)),
            })
        }
    }

    /// Destinazione Direct3D dello strato del vetro (con larghezza e altezza in pixel).
    pub fn glass_target(&self) -> Option<(ID3D11RenderTargetView, u32, u32)> {
        if let Some(l) = self.glass_layer.borrow().as_ref() {
            return Some((l.1.clone(), l.2, l.3));
        }
        unsafe {
            let d = self.swap.GetDesc1().ok()?;
            let swap = self.factory.CreateSwapChainForComposition(&self.dxgi, &d, None).ok()?;
            let buf: ID3D11Texture2D = swap.GetBuffer(0).ok()?;
            let mut rtv = None;
            self.d3d.CreateRenderTargetView(&buf, None, Some(&mut rtv)).ok()?;
            let rtv = rtv?;
            // il vetro diventa la base, il disegno di sempre (con le sue barre) ci sta sopra
            let base = self.dcomp.CreateVisual().ok()?;
            base.SetContent(&swap).ok()?;
            // il visual di sempre si stacca dalla finestra e diventa figlio della base
            let r = self._target.SetRoot(None);
            let r2 = base.AddVisual(&self.root, false, None);
            let r3 = self._target.SetRoot(&base);
            if r.is_err() || r2.is_err() || r3.is_err() {
                eprintln!("glass layer: {r:?} {r2:?} {r3:?}");
                let _ = self._target.SetRoot(&self.root);
                let _ = self.dcomp.Commit();
                return None;
            }
            self.dcomp.Commit().ok()?;
            *self.glass_layer.borrow_mut() = Some((swap, rtv.clone(), d.Width, d.Height, base));
            Some((rtv, d.Width, d.Height))
        }
    }

    /// Mostra il vetro appena disegnato.
    pub fn glass_present(&self) {
        if let Some(l) = self.glass_layer.borrow().as_ref() {
            unsafe {
                let _ = l.0.Present(1, DXGI_PRESENT(0));
            }
        }
    }

    /// Toglie il vetro (strato trasparente), se c'era.
    pub fn glass_clear(&self) {
        if let Some(l) = self.glass_layer.borrow().as_ref() {
            unsafe {
                if let Ok(ctx) = self.d3d.GetImmediateContext() {
                    ctx.ClearRenderTargetView(&l.1, &[0.0, 0.0, 0.0, 0.0]);
                }
                let _ = l.0.Present(1, DXGI_PRESENT(0));
            }
        }
    }

    pub fn has_glass_layer(&self) -> bool {
        self.glass_layer.borrow().is_some()
    }

    /// Pixel dello strato del vetro (solo per le prove).
    pub fn glass_pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        let l = self.glass_layer.borrow();
        let l = l.as_ref()?;
        unsafe {
            let buf: ID3D11Texture2D = l.0.GetBuffer(0).ok()?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            buf.GetDesc(&mut d);
            d.Usage = D3D11_USAGE_STAGING;
            d.BindFlags = 0;
            d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            d.MiscFlags = 0;
            let mut st = None;
            self.d3d.CreateTexture2D(&d, None, Some(&mut st)).ok()?;
            let st = st?;
            let ctx = self.d3d.GetImmediateContext().ok()?;
            ctx.CopyResource(&st, &buf);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m)).ok()?;
            let mut out = Vec::with_capacity((d.Width * d.Height * 4) as usize);
            for y in 0..d.Height {
                out.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add((y * m.RowPitch) as usize), (d.Width * 4) as usize));
            }
            ctx.Unmap(&st, 0);
            Some((d.Width, d.Height, out))
        }
    }

    pub fn begin(&self) {
        unsafe {
            self.dc.BeginDraw();
            self.dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        }
    }

    /// Chiude il disegno e lo mostra; con `snap` restituisce anche i pixel (solo per le prove).
    pub fn end_snap(&self, snap: bool) -> Result<Option<(u32, u32, Vec<u8>)>> {
        unsafe {
            self.dc.EndDraw(None, None)?;
            let shot = if snap { self.snapshot() } else { None };
            self.swap.Present(1, DXGI_PRESENT(0)).ok()?;
            Ok(shot)
        }
    }

    unsafe fn snapshot(&self) -> Option<(u32, u32, Vec<u8>)> {
        let target = self.dc.GetTarget().ok()?;
        let tb: ID2D1Bitmap1 = target.cast().ok()?;
        let size = tb.GetPixelSize();
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            colorContext: ManuallyDrop::new(None),
        };
        let cpu = self.dc.CreateBitmap(size, None, 0, &props).ok()?;
        cpu.CopyFromBitmap(None, &tb, None).ok()?;
        let m = cpu.Map(D2D1_MAP_OPTIONS_READ).ok()?;
        let mut out = Vec::with_capacity((size.width * size.height * 4) as usize);
        for y in 0..size.height {
            let row = std::slice::from_raw_parts(m.bits.add((y * m.pitch) as usize), (size.width * 4) as usize);
            out.extend_from_slice(row);
        }
        let _ = cpu.Unmap();
        Some((size.width, size.height, out))
    }

    /// La finestra ha cambiato misura: stessa swapchain, buffer nuovi.
    pub fn resize(&mut self, w: u32, h: u32) -> Result<()> {
        unsafe {
            self.dc.SetTarget(None);
            self.swap.ResizeBuffers(0, w.max(1), h.max(1), DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            let surface: IDXGISurface = self.swap.GetBuffer(0)?;
            let dpi = 96.0 * self.scale;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: ManuallyDrop::new(None),
            };
            let bmp = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.dc.SetTarget(&bmp);
        }
        Ok(())
    }

    /// Rettangolo arrotondato con una sfumatura in diagonale (sfondi delle anteprime, icone).
    pub fn grad_rr(&self, r: Rc, rad: f32, a: Col, b: Col) {
        let stop = |c: Col, p: f32| D2D1_GRADIENT_STOP { position: p, color: D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 } };
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
        unsafe {
            let dc: &ID2D1RenderTarget = &self.dc;
            let Ok(st) = dc.CreateGradientStopCollection(&[stop(a, 0.0), stop(b, 1.0)], D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let p = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: r.x, y: r.y }, endPoint: D2D_POINT_2F { x: r.x + r.w, y: r.y + r.h } };
            let Ok(br) = dc.CreateLinearGradientBrush(&p, None, &st) else { return };
            self.dc.FillRoundedRectangle(&rr, &br);
        }
    }

    fn set(&self, c: Col) -> &ID2D1SolidColorBrush {
        unsafe {
            self.brush.SetColor(&D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 });
        }
        &self.brush
    }

    pub fn fill_rr(&self, r: Rc, rad: f32, c: Col) {
        if c.3 <= 0.001 {
            return;
        }
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
        unsafe { self.dc.FillRoundedRectangle(&rr, self.set(c)) }
    }

    pub fn stroke_rr(&self, r: Rc, rad: f32, c: Col, width: f32) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
        unsafe { self.dc.DrawRoundedRectangle(&rr, self.set(c), width, None) }
    }

    pub fn circle(&self, cx: f32, cy: f32, rad: f32, c: Col) {
        let e = D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: rad, radiusY: rad };
        unsafe { self.dc.FillEllipse(&e, self.set(c)) }
    }

    /// Carattere per i prossimi testi di questa finestra (None = quello scelto per l'isola).
    pub fn set_family(&self, f: Option<&str>) {
        *self.family_over.borrow_mut() = f.map(|s| s.to_string());
    }

    /// Tutte le famiglie di caratteri installate, in ordine alfabetico.
    pub fn font_families(&self) -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            let mut col: Option<IDWriteFontCollection> = None;
            if self.dwrite.GetSystemFontCollection(&mut col, false).is_err() {
                return out;
            }
            let Some(col) = col else { return out };
            for i in 0..col.GetFontFamilyCount() {
                let Ok(fam) = col.GetFontFamily(i) else { continue };
                let Ok(names) = fam.GetFamilyNames() else { continue };
                let mut idx = 0u32;
                let mut exists = BOOL(0);
                let _ = names.FindLocaleName(w!("en-us"), &mut idx, &mut exists);
                if !exists.as_bool() {
                    idx = 0;
                }
                let len = names.GetStringLength(idx).unwrap_or(0);
                let mut buf = vec![0u16; len as usize + 1];
                if names.GetString(idx, &mut buf).is_ok() {
                    let s = String::from_utf16_lossy(&buf[..len as usize]);
                    if !s.starts_with('@') && !s.is_empty() {
                        out.push(s);
                    }
                }
            }
        }
        out.sort_by_key(|s| s.to_lowercase());
        out.dedup();
        out
    }

    pub fn format(&self, size: f32, weight: i32, font: Font) -> IDWriteTextFormat {
        let fam_name = if font == Font::Text { self.family_over.borrow().clone().unwrap_or_else(text_family) } else { String::new() };
        let fid = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            fam_name.hash(&mut h);
            h.finish()
        };
        let key = ((size * 10.0) as u32, weight, font, fid);
        if let Some(f) = self.formats.borrow().get(&key) {
            return f.clone();
        }
        let f = unsafe {
            let family: HSTRING = match font {
                Font::Text => HSTRING::from(fam_name.as_str()),
                Font::Icon => self.icon_family.clone(),
            };
            let f = self
                .dwrite
                .CreateTextFormat(&family, None, DWRITE_FONT_WEIGHT(weight), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("it-it"))
                .or_else(|_| self.dwrite.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT(weight), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("it-it")))
                .expect("font");
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&f) {
                let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                let _ = f.SetTrimming(&t, &sign);
            }
            f
        };
        self.formats.borrow_mut().insert(key, f.clone());
        f
    }

    pub fn text(&self, s: &str, size: f32, weight: i32, r: Rc, al: Al, c: Col) {
        self.text_f(s, size, weight, Font::Text, r, al, c)
    }

    /// Icona vettoriale (viewBox 24) di lato `size`, centrata nel rettangolo.
    pub fn svg(&self, ic: crate::svg::Ic, size: f32, r: Rc, c: Col, flip: bool) {
        if c.3 <= 0.001 {
            return;
        }
        let geom = {
            let mut cache = self.icons.borrow_mut();
            match cache.get(&ic) {
                Some(g) => g.clone(),
                None => match crate::svg::geometry(&self.d2d, crate::svg::path(ic)) {
                    Some(g) => {
                        cache.insert(ic, g.clone());
                        g
                    }
                    None => return,
                },
            }
        };
        let s = size / 24.0;
        let x = r.x + (r.w - size) / 2.0;
        let y = r.y + (r.h - size) / 2.0;
        unsafe {
            let (m22, m32) = if flip { (-s, y + size) } else { (s, y) };
            let (k, zx, zy) = self.zoom.get();
            self.dc.SetTransform(&Matrix3x2 { M11: s * k, M12: 0.0, M21: 0.0, M22: m22 * k, M31: x * k + zx, M32: m32 * k + zy });
            self.dc.FillGeometry(&geom, self.set(c), None);
            self.dc.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: zx, M32: zy });
        }
    }

    pub fn text_f(&self, s: &str, size: f32, weight: i32, font: Font, r: Rc, al: Al, c: Col) {
        if s.is_empty() || c.3 <= 0.001 {
            return;
        }
        let s = crate::i18n::tr(s);
        let wide: Vec<u16> = s.encode_utf16().collect();
        self.draw_wide(&wide, size, weight, font, r, al, c);
    }

    fn draw_wide(&self, s: &[u16], size: f32, weight: i32, font: Font, r: Rc, al: Al, c: Col) {
        let f = self.format(size, weight, font);
        unsafe {
            let _ = f.SetTextAlignment(match al {
                Al::L => DWRITE_TEXT_ALIGNMENT_LEADING,
                Al::C => DWRITE_TEXT_ALIGNMENT_CENTER,
                Al::R => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            self.dc.DrawText(s, &f, &r.d2d(), self.set(c), D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// Testo su più righe, a capo automatico, allineato in alto. Restituisce l'altezza usata.
    pub fn wrap(&self, s: &str, size: f32, weight: i32, x: f32, y: f32, w: f32, c: Col, draw: bool) -> f32 {
        let f = self.format(size, weight, Font::Text);
        let s = crate::i18n::tr(s);
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let Ok(l) = self.dwrite.CreateTextLayout(&wide, &f, w.max(1.0), 4000.0) else { return 0.0 };
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = l.GetMetrics(&mut m);
            if draw && c.3 > 0.001 {
                self.dc.DrawTextLayout(D2D_POINT_2F { x, y }, &l, self.set(c), D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            m.height
        }
    }

    /// Posizione (x, y) del cursore dopo l'ultimo carattere di un testo a capo automatico.
    pub fn caret(&self, s: &str, size: f32, weight: i32, w: f32) -> (f32, f32) {
        let f = self.format(size, weight, Font::Text);
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let Ok(l) = self.dwrite.CreateTextLayout(&wide, &f, w.max(1.0), 4000.0) else { return (0.0, 0.0) };
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            if wide.is_empty() {
                return (0.0, 0.0);
            }
            let (mut x, mut y) = (0.0f32, 0.0f32);
            let mut m = DWRITE_HIT_TEST_METRICS::default();
            if l.HitTestTextPosition(wide.len() as u32 - 1, true, &mut x, &mut y, &mut m).is_ok() {
                (x, m.top)
            } else {
                (0.0, 0.0)
            }
        }
    }

    /// Larghezza di un testo su una riga (in DIP).
    pub fn measure(&self, s: &str, size: f32, weight: i32) -> f32 {
        let f = self.format(size, weight, Font::Text);
        let s = crate::i18n::tr(s);
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            if let Ok(l) = self.dwrite.CreateTextLayout(&wide, &f, 2000.0, 100.0) {
                let mut m = DWRITE_TEXT_METRICS::default();
                if l.GetMetrics(&mut m).is_ok() {
                    return m.widthIncludingTrailingWhitespace;
                }
            }
        }
        0.0
    }

    /// Ingrandisce tutto ciò che si disegna dopo, attorno al punto (px, py); 1.0 = normale.
    pub fn set_zoom(&self, k: f32, px: f32, py: f32) {
        let z = (k, px - k * px, py - k * py);
        self.zoom.set(z);
        unsafe {
            self.dc.SetTransform(&Matrix3x2 { M11: z.0, M12: 0.0, M21: 0.0, M22: z.0, M31: z.1, M32: z.2 });
        }
    }

    /// Strato con maschera arrotondata e opacità: il contenuto non esce dall'isola.
    pub fn push_clip(&self, r: Rc, rad: f32, opacity: f32) -> bool {
        unsafe {
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
            let Ok(geom) = self.d2d.CreateRoundedRectangleGeometry(&rr) else { return false };
            let Ok(g) = geom.cast::<ID2D1Geometry>() else { return false };
            let mut p = D2D1_LAYER_PARAMETERS1 {
                contentBounds: D2D_RECT_F { left: -1e6, top: -1e6, right: 1e6, bottom: 1e6 },
                geometricMask: ManuallyDrop::new(Some(g)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 },
                opacity,
                opacityBrush: ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            self.dc.PushLayer(&p, None);
            ManuallyDrop::drop(&mut p.geometricMask);
            true
        }
    }

    pub fn pop_clip(&self) {
        unsafe { self.dc.PopLayer() }
    }

    pub fn bitmap_from_pbgra(&self, w: u32, h: u32, px: &[u8]) -> Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)> {
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: ManuallyDrop::new(None),
            };
            let bmp = self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr() as *const _), w * 4, &props).ok()?;
            let brush = self.dc.CreateBitmapBrush(&bmp, None, None).ok()?;
            let _ = brush.SetInterpolationMode1(D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC);
            Some((bmp, brush))
        }
    }

    /// Disegna una bitmap quadrata dentro un rettangolo arrotondato.
    /// Arco di cerchio (avanzamento): parte dall'alto, in senso orario, `frac` da 0 a 1.
    pub fn arc(&self, cx: f32, cy: f32, rad: f32, frac: f32, c: Col, width: f32) {
        let frac = frac.clamp(0.0, 1.0);
        if frac <= 0.001 {
            return;
        }
        if frac >= 0.999 {
            let e = D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: rad, radiusY: rad };
            unsafe { self.dc.DrawEllipse(&e, self.set(c), width, None) }
            return;
        }
        let a = frac * std::f32::consts::TAU;
        let end = D2D_POINT_2F { x: cx + rad * a.sin(), y: cy - rad * a.cos() };
        unsafe {
            let Ok(geo) = self.d2d.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(D2D_POINT_2F { x: cx, y: cy - rad }, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: end,
                size: D2D_SIZE_F { width: rad, height: rad },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if frac > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.dc.DrawGeometry(&geo, self.set(c), width, None);
            }
        }
    }

    /// Il logo di ClaylandUI (isola con la chiave inglese) dentro `r`.
    pub fn logo(&self, r: Rc) {
        static PX: &[u8] = include_bytes!("../res/logo128.bgra");
        let mut l = self.logo.borrow_mut();
        if l.is_none() {
            *l = self.bitmap_from_pbgra(128, 128, PX);
        }
        if let Some((_, b)) = l.as_ref() {
            self.image_rr(b, 128.0, r, 0.0, 1.0);
        }
    }

    pub fn image_rr(&self, brush: &ID2D1BitmapBrush1, src_px: f32, r: Rc, rad: f32, opacity: f32) {
        unsafe {
            let s = r.w / src_px;
            let m = Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: r.h / src_px, M31: r.x, M32: r.y };
            brush.SetTransform(&m);
            brush.SetOpacity(opacity);
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
            self.dc.FillRoundedRectangle(&rr, brush);
        }
    }
}

fn pick_icon_font(dw: &IDWriteFactory) -> HSTRING {
    unsafe {
        let mut coll: Option<IDWriteFontCollection> = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_ok() {
            if let Some(c) = coll {
                let mut idx = 0u32;
                let mut exists = BOOL(0);
                if c.FindFamilyName(w!("Segoe Fluent Icons"), &mut idx, &mut exists).is_ok() && exists.as_bool() {
                    return HSTRING::from("Segoe Fluent Icons");
                }
            }
        }
    }
    HSTRING::from("Segoe MDL2 Assets")
}

/// Barre dell'equalizzatore animate dal compositore di Windows (zero CPU nel nostro processo).
pub struct Eq {
    bars: Vec<IDCompositionVisual2>,
    surface: Option<IDCompositionSurface>,
    color: Col,
    pub shown: bool,
}

pub const EQ_W: f32 = 3.0;
pub const EQ_H: f32 = 14.0;
pub const EQ_GAP: f32 = 2.0;
pub const EQ_N: usize = 4;

impl Eq {
    pub fn new() -> Eq {
        Eq { bars: Vec::new(), surface: None, color: Col(0.0, 0.0, 0.0, 0.0), shown: false }
    }

    fn ensure(&mut self, g: &Gfx, color: Col) -> Result<()> {
        unsafe {
            let pw = (EQ_W * g.scale).round().max(2.0) as u32;
            let ph = (EQ_H * g.scale).round() as u32;
            if self.surface.is_none() {
                let s = g.dcomp.CreateSurface(pw, ph, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ALPHA_MODE_PREMULTIPLIED)?;
                self.surface = Some(s);
                self.color = Col(-1.0, 0.0, 0.0, 0.0);
            }
            if self.color != color {
                let s = self.surface.as_ref().unwrap();
                let mut off = POINT::default();
                let dc: ID2D1DeviceContext = s.BeginDraw(None, &mut off)?;
                dc.SetDpi(96.0, 96.0);
                dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
                let b = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: color.0, g: color.1, b: color.2, a: color.3 }, None)?;
                let x = off.x as f32;
                let y = off.y as f32;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: x, top: y, right: x + pw as f32, bottom: y + ph as f32 },
                    radiusX: pw as f32 / 2.0,
                    radiusY: pw as f32 / 2.0,
                };
                dc.FillRoundedRectangle(&rr, &b);
                s.EndDraw()?;
                self.color = color;
            }
            if self.bars.is_empty() {
                // Come nel widget: ogni barra sale e scende (0.3 -> 1 -> 0.3) in 0.9 s, sfasate tra loro.
                let delays = [0.0f32, 0.3, 0.6, 0.15];
                const N: usize = 18;
                let dt = 0.9f64 / N as f64;
                for delay in delays {
                    let v = g.dcomp.CreateVisual()?;
                    v.SetContent(self.surface.as_ref().unwrap())?;
                    let st = g.dcomp.CreateScaleTransform()?;
                    st.SetCenterY2(ph as f32)?;
                    let a = g.dcomp.CreateAnimation()?;
                    let f: Vec<f32> = (0..=N)
                        .map(|k| {
                            let t = (k as f32 / N as f32 + delay / 0.9) * std::f32::consts::TAU;
                            0.65 - 0.35 * t.cos()
                        })
                        .collect();
                    for k in 0..N {
                        let slope = (f[k + 1] - f[k]) / dt as f32;
                        a.AddCubic(k as f64 * dt, f[k], slope, 0.0, 0.0)?;
                    }
                    let total = (f.len() - 1) as f64 * dt;
                    a.AddRepeat(total, total)?;
                    st.SetScaleY(&a)?;
                    v.SetTransform(&st)?;
                    self.bars.push(v);
                }
            }
        }
        Ok(())
    }

    /// Mostra le barre in (x, y) DIP relativi alla finestra. `None` le nasconde.
    pub fn update(&mut self, g: &Gfx, at: Option<(f32, f32)>, color: Col) {
        let want = at.is_some();
        if want {
            if self.ensure(g, color).is_err() {
                return;
            }
        }
        unsafe {
            if want && !self.shown {
                for v in &self.bars {
                    let _ = g.root.AddVisual(v, true, None);
                }
                self.shown = true;
            } else if !want && self.shown {
                for v in &self.bars {
                    let _ = g.root.RemoveVisual(v);
                }
                self.shown = false;
            }
            if let Some((x, y)) = at {
                for (i, v) in self.bars.iter().enumerate() {
                    let px = ((x + i as f32 * (EQ_W + EQ_GAP)) * g.scale).round();
                    let _ = v.SetOffsetX2(px);
                    let _ = v.SetOffsetY2((y * g.scale).round());
                }
            }
            let _ = g.dcomp.Commit();
        }
    }
}


static TEXT_FAMILY: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Carattere dei testi per tutte le finestre di questo processo (isola, barra, anteprime).
pub fn set_text_family(name: &str) {
    *TEXT_FAMILY.write().unwrap() = Some(name.to_string());
}

fn text_family() -> String {
    TEXT_FAMILY.read().unwrap().clone().unwrap_or_else(|| crate::cfg::DEFAULT_FONT.to_string())
}

/// Aspetta il prossimo aggiornamento dello schermo (ritmo delle animazioni).
/// Prima si usava DwmFlush, che su alcuni PC aspetta fino a 250 ms quando il desktop è fermo
/// (animazioni a 4 fotogrammi al secondo). Qui si calcola il momento dal ritmo dello schermo e
/// si dorme con un timer preciso, al massimo un fotogramma. Isola e barra girano sullo stesso
/// thread: se una ha già aspettato questo giro, l'altra non aspetta di nuovo.
pub fn pace() {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS};
    struct Timer(HANDLE);
    impl Drop for Timer {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    thread_local! {
        static TIMER: Option<Timer> = unsafe { CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).ok().map(Timer) };
        static LAST: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    }
    unsafe {
        let (mut now, mut freq) = (0i64, 1i64);
        let _ = QueryPerformanceCounter(&mut now);
        let _ = QueryPerformanceFrequency(&mut freq);
        let freq = freq.max(1);
        let mut ti = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
        let (mut period, mut vb) = (freq / 60, now);
        if DwmGetCompositionTimingInfo(windows::Win32::Foundation::HWND::default(), &mut ti).is_ok() && ti.qpcRefreshPeriod > 0 {
            let p = ti.qpcRefreshPeriod as i64;
            // tra 30 e 500 Hz, altrimenti 60
            if p >= freq / 500 && p <= freq / 30 {
                period = p;
                vb = ti.qpcVBlank as i64;
            }
        }
        // già aspettato questo giro (l'altra finestra): niente seconda attesa
        let last = LAST.with(|l| l.get());
        if last != 0 && now >= last && now < last + period / 2 {
            return;
        }
        let k = if now >= vb { (now - vb) / period + 1 } else { 0 };
        let next = vb + k * period;
        let wait = (next - now).clamp(0, period);
        LAST.with(|l| l.set(now + wait));
        if wait <= 0 {
            return;
        }
        let ok = TIMER.with(|t| {
            let Some(t) = t else { return false };
            let due = -((wait as i128 * 10_000_000 / freq as i128) as i64).max(1);
            if SetWaitableTimer(t.0, &due, 0, None, None, false).is_err() {
                return false;
            }
            let _ = WaitForSingleObject(t.0, 50);
            true
        });
        if !ok {
            std::thread::sleep(std::time::Duration::from_micros((wait as i128 * 1_000_000 / freq as i128) as u64));
        }
    }
}

//! Vetro liquido per isola e barra: un materiale che rifrange quello che c'è dietro.
//!
//! Come funziona:
//! - lo schermo dietro si legge con Windows.Graphics.Capture (una cattura per monitor, solo mentre
//!   una finestra col vetro è visibile; mai nei giochi). Le nostre finestre sono escluse dalla
//!   cattura, così il vetro non vede sé stesso. Windows manda un fotogramma solo quando qualcosa
//!   cambia (al massimo 30 al secondo) e dice quali zone sono cambiate: si ridisegna solo se la
//!   zona tocca la forma di vetro;
//! - il fotogramma resta sulla scheda video (una copia con le mipmap, per sfocare quasi gratis);
//! - uno shader disegna la forma (anche più forme che si fondono come gocce): sfocatura, lente che
//!   piega lo sfondo ai bordi con un filo di aberrazione cromatica, riflessi sottili sui bordi che
//!   seguono il mouse (luce), ombreggiatura di profondità, colore a scelta e un velo che si adatta
//!   punto per punto perché il testo resti leggibile;
//! - la luminosità media dietro il vetro si rilegge (in ritardo di un fotogramma, senza fermare la
//!   scheda video) per scegliere testo chiaro o scuro.
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::core::*;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::Fxc::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::WinRT::Direct3D11::*;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::Gfx;

/// Forme al massimo per finestra (isola + bolle, barra).
pub const MAX_SHAPES: usize = 6;
const LUM_N: u32 = 16;

/// Messaggio "c'è un fotogramma nuovo dietro": la finestra chiama `pump`.
pub fn msg() -> u32 {
    static M: OnceLock<u32> = OnceLock::new();
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("ClaylandUI.Glass")) })
}

/// Una forma in pixel della finestra: x, y, larghezza, altezza, raggio degli angoli.
#[derive(Clone, Copy)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
}

/// Come disegnare il vetro in questo fotogramma.
#[derive(Clone, Copy)]
pub struct Params {
    /// px per DIP
    pub scale: f32,
    /// posizione del mouse (px della finestra): la luce dei riflessi lo segue
    pub light: Option<(f32, f32)>,
    /// 0..1: dito premuto sul vetro (la lente si fa più forte)
    pub press: f32,
    /// 0..1: movimento (forma che cambia), dà un filo di profondità in più
    pub motion: f32,
    /// opacità di tutto il vetro (animazioni di comparsa)
    pub opacity: f32,
}

struct Cap {
    hmon: isize,
    rect: RECT,
    dev: usize,
    _item: GraphicsCaptureItem,
    wdev: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// intervallo minimo tra i fotogrammi catturati (100 ns) in uso
    interval: i64,
    tex: Option<(ID3D11Texture2D, ID3D11ShaderResourceView, u32, u32, u32)>,
    mips_dirty: bool,
    have: bool,
    hwnds: Arc<Mutex<Vec<isize>>>,
    pending: Arc<AtomicBool>,
    /// sfondo fermo (finestre visibili nelle dirette): c'è già una foto pulita?
    clean: bool,
    /// foto pulita chiesta: quando (100 ns, stesso orologio dei fotogrammi) e da quando (per arrendersi)
    snap: Option<(i64, std::time::Instant)>,
    /// quando è arrivata l'ultima foto pulita: subito dopo le nostre finestre ricompaiono nella
    /// cattura, e quel cambiamento non è sfondo nuovo
    snap_done: Option<std::time::Instant>,
    /// un cambiamento è arrivato mentre le nostre finestre si ridisegnavano (non si sa se era
    /// sfondo): foto di controllo a questo momento
    verify_at: Option<std::time::Instant>,
}

impl Drop for Cap {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

struct View {
    hwnd: isize,
    hmon: isize,
    /// angolo in alto a sinistra della finestra (px dello schermo)
    origin: (i32, i32),
    /// zona che conta, px dello schermo (le forme col loro margine)
    interest: RECT,
    dirty: bool,
    lum: f32,
    dark_text: bool,
    lum_known: bool,
    stage: Option<ID3D11Texture2D>,
    /// (larghezza, altezza) copiate nella texture da rileggere; tentativi rimasti
    stage_wait: Option<(u32, u32, u8)>,
    /// sfondo cambiato: va rifatta la copia per la luminosità
    need_lum: bool,
    lum_t: Option<std::time::Instant>,
    /// rettangolo della finestra (px dello schermo)
    win: RECT,
    /// ultima volta che questa finestra ha mostrato qualcosa (vetro o disegno): Windows segna
    /// la sua zona come cambiata nel fotogramma catturato dopo, e non va presa per uno sfondo nuovo
    shown_t: Option<std::time::Instant>,
    /// dispositivo grafico di `stage`
    stage_dev: usize,
}

struct Pipe {
    dev: usize,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    samp: ID3D11SamplerState,
}

#[derive(Default)]
struct State {
    caps: Vec<Cap>,
    views: Vec<View>,
    pipe: Option<Pipe>,
    pipe_failed: bool,
    /// fino a quando catturare veloce (mouse sopra, animazioni)
    fast_until: Option<std::time::Instant>,
}

/// fotogrammi catturati: 30 al secondo col mouse sopra o durante le animazioni, 12 a riposo
/// (lo sfondo è sfocato: non serve di più, e il costo va coi fotogrammi)
const FAST: i64 = 333_333;
const SLOW: i64 = 833_333;
/// dopo che una nostra finestra ha mostrato qualcosa, per questo tempo le zone cambiate tutte
/// dentro di lei sono "nostre"
const OWN_MS: u128 = 150;

thread_local! {
    static ST: RefCell<State> = RefCell::new(State::default());
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Consts {
    rect: [[f32; 4]; MAX_SHAPES],
    rad: [[f32; 4]; MAX_SHAPES],
    tint: [f32; 4],
    /// forme, sfocatura (lod), forza della lente (px), larghezza del bordo-lente (px)
    p0: [f32; 4],
    /// luce x, y (px), luce dal mouse (0/1), opacità
    p1: [f32; 4],
    /// testo scuro (0/1), adattamento, fusione delle forme (px), aberrazione (px)
    p2: [f32; 4],
    /// 1/larghezza, 1/altezza del monitor, spostamento x, y della finestra nel monitor
    p3: [f32; 4],
    /// scala (px per DIP), riflessi, profondità, -
    p4: [f32; 4],
}

const HLSL: &str = r#"
Texture2D T : register(t0);
SamplerState S : register(s0);
cbuffer C : register(b0) {
    float4 R[6]; float4 Q[6]; float4 tint; float4 p0; float4 p1; float4 p2; float4 p3; float4 p4;
};
struct VO { float4 pos : SV_Position; };
VO vs(uint id : SV_VertexID) {
    VO o;
    float2 t = float2((id << 1) & 2, id & 2);
    o.pos = float4(t * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}
float sdbox(float2 p, float4 r, float rad) {
    float2 c = (r.xy + r.zw) * 0.5;
    float2 h = (r.zw - r.xy) * 0.5;
    rad = min(rad, min(h.x, h.y));
    float2 q = abs(p - c) - h + rad;
    return length(max(q, 0)) + min(max(q.x, q.y), 0) - rad;
}
float smin(float a, float b, float k) {
    float h = saturate(0.5 + 0.5 * (b - a) / k);
    return lerp(b, a, h) - k * h * (1 - h);
}
float sdf(float2 p) {
    float d = 1e5;
    int n = (int)p0.x;
    [unroll] for (int i = 0; i < 6; i++) {
        if (i < n) d = smin(d, sdbox(p, R[i], Q[i].x), max(p2.z, 0.01));
    }
    return d;
}
float3 blur(float2 uv, float lod) {
    float2 o = exp2(lod) * 0.6 * p3.xy;
    float3 c = T.SampleLevel(S, uv, lod).rgb * 0.36;
    c += T.SampleLevel(S, uv + float2( o.x,  o.y), lod).rgb * 0.16;
    c += T.SampleLevel(S, uv + float2(-o.x,  o.y), lod).rgb * 0.16;
    c += T.SampleLevel(S, uv + float2( o.x, -o.y), lod).rgb * 0.16;
    c += T.SampleLevel(S, uv + float2(-o.x, -o.y), lod).rgb * 0.16;
    return c;
}
float4 ps(VO i) : SV_Target {
    float2 p = i.pos.xy;
    float d = sdf(p);
    if (d > 1.0) return float4(0, 0, 0, 0);
    // bordo sfumato su un pixel esatto dello schermo
    float fw = max(length(float2(ddx(d), ddy(d))), 0.6);
    float aa = saturate(0.5 - d / fw);
    float e = 0.75;
    float2 g = float2(sdf(p + float2(e, 0)) - sdf(p - float2(e, 0)), sdf(p + float2(0, e)) - sdf(p - float2(0, e)));
    float2 n = g / max(length(g), 1e-4);
    float sc = p4.x;
    // profilo della cupola: ripido al bordo, piatto al centro
    float t = saturate(-d / p0.w);
    float edge = 1 - t;
    float prof = edge * edge;
    float bend = prof * edge;
    // lente: ai bordi si vede lo sfondo appena oltre la forma, piegato verso l'interno
    float2 off = n * bend * p0.z;
    float2 base = (p + p3.zw) * p3.xy;
    float2 uv = (p + off + p3.zw) * p3.xy;
    float lod = p0.y;
    float ca = bend * p2.w;
    float3 col;
    col.r = blur(uv + n * ca * p3.xy, lod).r;
    col.g = blur(uv, lod).g;
    col.b = blur(uv - n * ca * p3.xy, lod).b;
    float3 W = float3(0.2126, 0.7152, 0.0722);
    // colore del vetro
    col = lerp(col, tint.rgb, tint.a);
    // leggibilità: la luce di fondo (molto sfocata) si tiene lontana dal colore del testo
    float lb = dot(lerp(T.SampleLevel(S, base, lod + 2.5).rgb, tint.rgb, tint.a), W);
    bool dark = p2.x > 0.5;
    if (dark) {
        col = lerp(col, float3(1, 1, 1), 0.10);
        float k = saturate((0.70 - lb) / max(1.0 - lb, 0.05)) * p2.y;
        col = lerp(col, float3(1, 1, 1), k);
    } else {
        col = lerp(col, float3(0, 0, 0), 0.12);
        float k = saturate((lb - 0.30) / max(lb, 0.05)) * p2.y;
        col = lerp(col, float3(0, 0, 0), k * 0.92);
    }
    // luce: dal mouse se c'è, altrimenti dall'alto a sinistra
    float2 ld = normalize(float2(-0.55, -0.85));
    if (p1.z > 0.5) {
        float2 v = p1.xy - p;
        ld = v / max(length(v), 1.0);
    }
    float ndl = dot(n, ld);
    // profondità: il bordo lontano dalla luce un po' più scuro, quello vicino più chiaro
    col *= 1 - bend * 0.16 * saturate(-ndl) * p4.z;
    col += bend * 0.10 * saturate(ndl) * p4.z;
    // bagliore interno (fresnel) e riflessi sottili sul bordo, doppi come nel vetro vero
    col += prof * prof * (dark ? 0.06 : 0.05);
    // linea di luce sottile e liscia appena dentro il bordo (profilo a campana, niente scalini),
    // più chiara dal lato della luce e un filo anche da quello opposto, più un alone morbido
    float x = -d;
    float lw = 0.85 * sc;
    float rim = exp(-2.2 * pow((x - 1.0 * sc) / lw, 2));
    float halo = exp(-x / (4.0 * sc));
    float lit = pow(saturate(ndl), 2);
    float spec = rim * (0.16 + 0.62 * lit + 0.26 * pow(saturate(-ndl), 3)) + halo * lit * 0.10;
    float glint = pow(prof, 3) * pow(saturate(ndl), 8) * 0.22;
    col += (spec + glint) * p4.y;
    col = saturate(col);
    float a = aa * p1.w;
    return float4(col * a, a);
}
"#;

unsafe fn compile(entry: PCSTR, target: PCSTR) -> Option<Vec<u8>> {
    let mut code: Option<ID3DBlob> = None;
    let mut err: Option<ID3DBlob> = None;
    let r = D3DCompile(HLSL.as_ptr() as *const _, HLSL.len(), s!("glass"), None, None, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, Some(&mut err));
    if r.is_err() {
        if let Some(e) = err {
            let s = std::slice::from_raw_parts(e.GetBufferPointer() as *const u8, e.GetBufferSize());
            eprintln!("glass shader: {}", String::from_utf8_lossy(s));
        }
        return None;
    }
    let b = code?;
    Some(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec())
}

/// Shader già compilato, salvato su disco (compilarlo costa ~0,2 s e bloccherebbe l'avvio).
fn cache_path(entry: &str) -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    HLSL.hash(&mut h);
    env!("CARGO_PKG_VERSION").hash(&mut h);
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("ClaylandUI").join(format!("glass-{:016x}-{entry}.bin", h.finish()))
}

fn blob(entry: &str, target: &str) -> Option<Vec<u8>> {
    let p = cache_path(entry);
    if std::env::var("DI_NOCACHE").is_ok() {
        let e = std::ffi::CString::new(entry).ok()?;
        let t = std::ffi::CString::new(target).ok()?;
        return unsafe { compile(PCSTR(e.as_ptr() as *const u8), PCSTR(t.as_ptr() as *const u8)) };
    }
    if let Ok(b) = std::fs::read(&p) {
        if b.len() > 16 {
            return Some(b);
        }
    }
    let e = std::ffi::CString::new(entry).ok()?;
    let t = std::ffi::CString::new(target).ok()?;
    let b = unsafe { compile(PCSTR(e.as_ptr() as *const u8), PCSTR(t.as_ptr() as *const u8))? };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&p, &b);
    Some(b)
}

static WARM: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// All'avvio, col vetro acceso: prepara gli shader in sottofondo, mentre si apre il resto.
pub fn warm() {
    if let Ok(mut w) = WARM.lock() {
        if w.is_none() {
            *w = std::thread::Builder::new()
                .name("vetro".into())
                .spawn(|| {
                    let _ = blob("vs", "vs_4_0");
                    let _ = blob("ps", "ps_4_0");
                })
                .ok();
        }
    }
}

unsafe fn make_pipe(dev: &ID3D11Device) -> Option<Pipe> {
    // se la preparazione in sottofondo è in corso, si aspetta lei (di solito ha già finito)
    if let Some(h) = WARM.lock().ok().and_then(|mut w| w.take()) {
        let _ = h.join();
    }
    let vsb = blob("vs", "vs_4_0")?;
    let psb = blob("ps", "ps_4_0")?;
    let mut vs = None;
    dev.CreateVertexShader(&vsb, None, Some(&mut vs)).ok()?;
    let mut ps = None;
    dev.CreatePixelShader(&psb, None, Some(&mut ps)).ok()?;
    let bd = D3D11_BUFFER_DESC {
        ByteWidth: std::mem::size_of::<Consts>() as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut cb = None;
    dev.CreateBuffer(&bd, None, Some(&mut cb)).ok()?;
    let sd = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        MaxLOD: f32::MAX,
        ..Default::default()
    };
    let mut samp = None;
    dev.CreateSamplerState(&sd, Some(&mut samp)).ok()?;
    Some(Pipe { dev: dev.as_raw() as usize, vs: vs?, ps: ps?, cb: cb?, samp: samp? })
}

fn mon_rect(hmon: HMONITOR) -> RECT {
    unsafe {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(hmon, &mut mi);
        mi.rcMonitor
    }
}

/// Una volta sola, in un thread a parte: chiede a Windows la cattura senza il bordo giallo.
fn ask_borderless() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        std::thread::spawn(|| unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            let _ = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless).and_then(|op| op.get());
        });
    });
}

unsafe fn make_cap(dev: &ID3D11Device, hmon: HMONITOR) -> Option<Cap> {
    ask_borderless();
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ok()?;
    let item: GraphicsCaptureItem = interop.CreateForMonitor(hmon).ok()?;
    let dxgi: IDXGIDevice = dev.cast().ok()?;
    let wdev: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi).ok()?.cast().ok()?;
    let size = item.Size().ok()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&wdev, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size).ok()?;
    let session = pool.CreateCaptureSession(&item).ok()?;
    let _ = session.SetIsBorderRequired(false);
    let _ = session.SetIsCursorCaptureEnabled(false);
    let _ = session.SetDirtyRegionMode(GraphicsCaptureDirtyRegionMode::ReportOnly);
    let _ = session.SetMinUpdateInterval(TimeSpan { Duration: SLOW });
    let hwnds: Arc<Mutex<Vec<isize>>> = Arc::new(Mutex::new(Vec::new()));
    let pending = Arc::new(AtomicBool::new(false));
    let (h2, p2) = (hwnds.clone(), pending.clone());
    let m = msg();
    pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |_, _| {
        if !p2.swap(true, Ordering::AcqRel) {
            if let Ok(list) = h2.lock() {
                for &h in list.iter() {
                    let _ = PostMessageW(HWND(h as *mut _), m, WPARAM(0), LPARAM(0));
                }
            }
        }
        Ok(())
    }))
    .ok()?;
    session.StartCapture().ok()?;
    Some(Cap {
        hmon: hmon.0 as isize,
        rect: mon_rect(hmon),
        dev: dev.as_raw() as usize,
        _item: item,
        wdev,
        pool,
        session, interval: SLOW,
        tex: None,
        mips_dirty: false,
        have: false,
        hwnds,
        pending,
        clean: false,
        snap: None,
        snap_done: None,
        verify_at: None,
    })
}

/// Le nostre finestre restano visibili nelle condivisioni dello schermo: il vetro allora non può
/// catturare di continuo (vedrebbe sé stesso) e usa una foto dello sfondo fatta per un attimo
/// con le finestre escluse.
fn frozen() -> bool {
    let c = crate::cfg::get();
    c.glass && !c.capture_hide
}

/// Ora nello stesso orologio dei fotogrammi catturati (100 ns).
fn now_100ns() -> i64 {
    let (mut q, mut f) = (0i64, 1i64);
    unsafe {
        let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut q);
        let _ = windows::Win32::System::Performance::QueryPerformanceFrequency(&mut f);
    }
    (q as i128 * 10_000_000 / f.max(1) as i128) as i64
}

/// Foto dello sfondo fatte (per le prove).
static SNAPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Tempo minimo fra due foto dello sfondo (vetro fermo), in ms.
const SNAP_GAP: u64 = 250;

/// Foto di controllo fra `ms` (anche se nel frattempo non arrivano fotogrammi nuovi).
fn schedule_verify(ms: u32) {
    unsafe extern "system" fn tick(_h: HWND, _m: u32, id: usize, _t: u32) {
        let _ = KillTimer(HWND::default(), id);
        VERIFY_TIMER.with(|t| t.set(0));
        let mut again = None;
        ST.with(|s| {
            let Ok(mut s) = s.try_borrow_mut() else {
                again = Some(50);
                return;
            };
            let now = std::time::Instant::now();
            for c in s.caps.iter_mut() {
                let Some(t) = c.verify_at else { continue };
                if !frozen() || !c.clean || c.snap.is_some() {
                    c.verify_at = None;
                } else if t <= now {
                    c.verify_at = None;
                    c.clean = false;
                    c.snap = Some((now_100ns(), now));
                    crate::sys::set_glass_snap(true);
                } else {
                    again = Some(again.unwrap_or(u32::MAX).min((t - now).as_millis() as u32 + 10));
                }
            }
        });
        if let Some(ms) = again {
            schedule_verify(ms);
        }
    }
    thread_local!(static VERIFY_TIMER: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
    unsafe {
        let old = VERIFY_TIMER.with(|t| t.get());
        if old != 0 {
            let _ = KillTimer(HWND::default(), old);
        }
        let id = SetTimer(HWND::default(), 0, ms, Some(tick));
        VERIFY_TIMER.with(|t| t.set(id));
    }
}

/// Rifà la foto dello sfondo (impostazioni cambiate, schermo cambiato).
pub fn resnap() {
    ST.with(|s| {
        for c in s.borrow_mut().caps.iter_mut() {
            c.clean = false;
        }
    });
}

fn inter(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// La finestra usa il vetro: la si segue (e se serve parte la cattura del suo monitor).
pub fn track(hwnd: HWND, g: &Gfx) {
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let dev = g.d3d.clone();
        let dkey = dev.as_raw() as usize;
        ST.with(|s| {
            let s = &mut *s.borrow_mut();
            let h = hwnd.0 as isize;
            let hm = hmon.0 as isize;
            match s.views.iter_mut().find(|v| v.hwnd == h) {
                Some(v) => {
                    v.origin = (wr.left, wr.top);
                    v.win = wr;
                    v.hmon = hm;
                }
                None => s.views.push(View { hwnd: h, hmon: hm, origin: (wr.left, wr.top), interest: wr, dirty: true, lum: 0.0, dark_text: false, lum_known: false, stage: None, stage_wait: None, need_lum: true, lum_t: None, win: wr, shown_t: None, stage_dev: 0 }),
            }
            // cattura del monitor: nuova, o rifatta se il dispositivo grafico è cambiato
            s.caps.retain(|c| !(c.hmon == hm && c.dev != dkey));
            if !s.caps.iter().any(|c| c.hmon == hm) {
                crate::trace("cattura_inizio");
                let made = make_cap(&dev, hmon);
                crate::trace("cattura_fine");
                if let Some(c) = made {
                    s.caps.push(c);
                }
            }
            if let Some(c) = s.caps.iter_mut().find(|c| c.hmon == hm) {
                c.rect = mon_rect(hmon);
                if let Ok(mut l) = c.hwnds.lock() {
                    if !l.contains(&h) {
                        l.push(h);
                    }
                }
            }
            drop_unused(s);
        });
    }
}

/// Una nostra finestra ha appena mostrato un disegno nuovo (vedi `View::shown_t`).
pub fn note_present(hwnd: HWND) {
    ST.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            if let Some(v) = s.views.iter_mut().find(|v| v.hwnd == hwnd.0 as isize) {
                v.shown_t = Some(std::time::Instant::now());
            }
        }
    });
}

/// La finestra non usa più il vetro (nascosta, gioco, vetro spento).
pub fn untrack(hwnd: HWND) {
    ST.with(|s| {
        let s = &mut *s.borrow_mut();
        let h = hwnd.0 as isize;
        let before = s.views.len();
        s.views.retain(|v| v.hwnd != h);
        if s.views.len() != before {
            drop_unused(s);
        }
    });
}

/// Le catture senza più finestre si fermano subito.
fn drop_unused(s: &mut State) {
    let views = &s.views;
    s.caps.retain(|c| {
        let users: Vec<isize> = views.iter().filter(|v| v.hmon == c.hmon).map(|v| v.hwnd).collect();
        if let Ok(mut l) = c.hwnds.lock() {
            l.retain(|h| users.contains(h));
        }
        !users.is_empty()
    });
}

/// Fotogrammi nuovi dietro: si copiano (sulla scheda video). Vero se questa finestra va ridisegnata.
pub fn pump(hwnd: HWND) -> bool {
    ST.with(|s| {
        let s = &mut *s.borrow_mut();
        let fast = s.fast_until.is_some_and(|t| std::time::Instant::now() < t);
        let want = if fast { FAST } else { SLOW };
        let State { caps, views, .. } = s;
        for c in caps.iter_mut() {
            if c.interval != want {
                c.interval = want;
                let _ = c.session.SetMinUpdateInterval(TimeSpan { Duration: want });
            }
            if frozen() {
                if !c.clean && c.snap.is_none() {
                    c.snap = Some((now_100ns(), std::time::Instant::now()));
                    crate::sys::set_glass_snap(true);
                }
                // niente fotogramma pulito in tempo: si rimette tutto com'era e si riprova più tardi
                if c.snap.is_some_and(|(_, t)| t.elapsed().as_millis() > 1500) {
                    c.snap = None;
                    c.clean = c.have;
                }
            } else {
                c.clean = false;
                c.snap = None;
            }
            if !c.pending.swap(false, Ordering::AcqRel) {
                continue;
            }
            unsafe { take_frame(c, views) };
            // sfondo cambiato in questo fotogramma: la nuova foto si chiede subito (se lo schermo
            // poi resta fermo non arriverebbero altri fotogrammi a chiederla)
            if frozen() && !c.clean && c.snap.is_none() {
                c.snap = Some((now_100ns(), std::time::Instant::now()));
                crate::sys::set_glass_snap(true);
            }
        }
        if !caps.iter().any(|c| c.snap.is_some()) {
            crate::sys::set_glass_snap(false);
        }
        let h = hwnd.0 as isize;
        match views.iter_mut().find(|v| v.hwnd == h) {
            Some(v) => std::mem::replace(&mut v.dirty, false),
            None => false,
        }
    })
}

unsafe fn take_frame(c: &mut Cap, views: &mut [View]) {
    let mut last = None;
    while let Ok(f) = c.pool.TryGetNextFrame() {
        if let Some(old) = last.replace(f) {
            let _ = old.Close();
        }
    }
    let Some(f) = last else { return };
    if frozen() {
        // sfondo fermo: si prende solo il primo fotogramma arrivato dopo l'esclusione delle finestre
        let after = match c.snap {
            Some((t0, _)) => f.SystemRelativeTime().map(|t| t.Duration > t0 + 200_000).unwrap_or(false),
            None => false,
        };
        if c.clean || !after {
            // foto già fatta: se intorno al vetro è cambiato qualcosa (finestra spostata, pagina
            // nuova) se ne fa un'altra, così il vetro mostra quello che c'è davvero dietro.
            // Le zone dentro le nostre finestre sono il nostro disegno, non lo sfondo.
            if c.clean && c.snap.is_none() {
                if let Ok(list) = f.DirtyRegions() {
                    let now = std::time::Instant::now();
                    let mine: Vec<&View> = views.iter().filter(|v| v.hmon == c.hmon).collect();
                    // le nostre finestre contano come "nostro disegno" solo se hanno appena mostrato
                    // qualcosa (o sono appena ricomparse dopo la foto). Altrimenti un cambiamento
                    // dentro il loro rettangolo è sfondo vero: le finestre di isola e barra sono più
                    // grandi della pillola e trasparenti intorno (es. si scrive in una chat proprio
                    // sotto la barra, un video, una pagina che scorre)
                    let grace = c.snap_done.is_some_and(|t| now.duration_since(t).as_millis() < 400);
                    let own: Vec<RECT> = mine.iter().filter(|v| grace || v.shown_t.is_some_and(|t| now.duration_since(t).as_millis() < OWN_MS)).map(|v| v.win).collect();
                    let inside = |r: &RECT, w: &RECT| r.left >= w.left && r.top >= w.top && r.right <= w.right && r.bottom <= w.bottom;
                    let mut unsure = false;
                    let changed = list.into_iter().any(|r| {
                        let r = RECT { left: c.rect.left + r.X, top: c.rect.top + r.Y, right: c.rect.left + r.X + r.Width, bottom: c.rect.top + r.Y + r.Height };
                        if r.right <= r.left || !mine.iter().any(|v| inter(&r, &v.interest)) {
                            return false;
                        }
                        if own.iter().any(|w| inside(&r, w)) {
                            unsure |= !grace;
                            return false;
                        }
                        true
                    });
                    if changed {
                        // al massimo una foto ogni SNAP_GAP ms: con un video o un'animazione dietro
                        // lo sfondo cambia a ogni fotogramma e rifarla ogni volta costerebbe CPU
                        // (e nelle dirette isola e barra lampeggerebbero di continuo)
                        let next = c.snap_done.map(|t| t + std::time::Duration::from_millis(SNAP_GAP));
                        match next {
                            Some(at) if at > now => {
                                if c.verify_at.map_or(true, |v| v > at) {
                                    c.verify_at = Some(at);
                                }
                                schedule_verify((at - now).as_millis() as u32 + 5);
                            }
                            _ => {
                                c.clean = false;
                                c.verify_at = None;
                            }
                        }
                    } else if unsure {
                        // finito di ridisegnarsi, una foto di controllo (se dietro è cambiato
                        // qualcosa nello stesso momento, ora si vede)
                        c.verify_at = Some(now + std::time::Duration::from_millis(350));
                        schedule_verify(400);
                    }
                }
            }
            let _ = f.Close();
            return;
        }
        c.clean = true;
        c.snap = None;
        c.snap_done = Some(std::time::Instant::now());
        SNAPS.fetch_add(1, Ordering::Relaxed);
        c.have = false;
    }
    let size = c._item.Size().unwrap_or_default();
    let cs = f.ContentSize().unwrap_or(size);
    let tex: Option<ID3D11Texture2D> = f.Surface().and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>()).and_then(|a| a.GetInterface()).ok();
    let Some(src) = tex else {
        let _ = f.Close();
        return;
    };
    let mut d = D3D11_TEXTURE2D_DESC::default();
    src.GetDesc(&mut d);
    let (w, h) = (cs.Width.max(1) as u32, cs.Height.max(1) as u32);
    if d.Width < w || d.Height < h || (cs.Width != size.Width || cs.Height != size.Height) {
        // risoluzione cambiata: si rifà la riserva di fotogrammi
        let _ = f.Close();
        let _ = c.pool.Recreate(&c.wdev, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size);
        c.tex = None;
        c.have = false;
        return;
    }
    let dev: ID3D11Device = match src.GetDevice() {
        Ok(d) => d,
        Err(_) => {
            let _ = f.Close();
            return;
        }
    };
    if c.tex.as_ref().map(|t| (t.2, t.3)) != Some((w, h)) {
        // lo shader legge al massimo il livello 7: gli altri sarebbero lavoro in più
        let levels = (32 - (w.max(h)).leading_zeros()).min(8);
        let td = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: levels,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
        };
        let mut t = None;
        if dev.CreateTexture2D(&td, None, Some(&mut t)).is_err() {
            let _ = f.Close();
            return;
        }
        let Some(t) = t else { return };
        let mut srv = None;
        if dev.CreateShaderResourceView(&t, None, Some(&mut srv)).is_err() {
            let _ = f.Close();
            return;
        }
        let Some(srv) = srv else { return };
        c.tex = Some((t, srv, w, h, levels));
        c.have = false;
    }
    let first = !c.have;
    if let (Ok(ctx), Some((t, ..))) = (dev.GetImmediateContext(), c.tex.as_ref()) {
        let bx = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
        ctx.CopySubresourceRegion(t, 0, 0, 0, 0, &src, 0, Some(&bx));
        c.mips_dirty = true;
        c.have = true;
    }
    // zone cambiate (px del monitor → px dello schermo)
    let dirty: Option<Vec<RECT>> = if first {
        None
    } else {
        f.DirtyRegions().ok().map(|list| {
            list.into_iter()
                .map(|r| RECT { left: c.rect.left + r.X, top: c.rect.top + r.Y, right: c.rect.left + r.X + r.Width, bottom: c.rect.top + r.Y + r.Height })
                .collect()
        })
    };
    // zone cambiate solo perché una nostra finestra ha appena mostrato qualcosa: non sono sfondo
    // nuovo (altrimenti il vetro si ridisegnerebbe da solo a ogni fotogramma)
    let now = std::time::Instant::now();
    let own: Vec<RECT> = views.iter().filter(|v| v.shown_t.is_some_and(|t| now.duration_since(t).as_millis() < OWN_MS)).map(|v| v.win).collect();
    let inside = |r: &RECT, w: &RECT| r.left >= w.left && r.top >= w.top && r.right <= w.right && r.bottom <= w.bottom;
    let dirty: Option<Vec<RECT>> = dirty.map(|l| {
        let n = l.len();
        let kept: Vec<RECT> = l.into_iter().filter(|r| !own.iter().any(|w| inside(r, w))).collect();
        // tutte nostre: nessun cambiamento (lista vuota vorrebbe dire "tutto cambiato")
        if n > 0 && kept.is_empty() {
            vec![RECT::default()]
        } else {
            kept
        }
    });
    for v in views.iter_mut().filter(|v| v.hmon == c.hmon) {
        let hit = match &dirty {
            Some(list) if !list.is_empty() => list.iter().any(|r| r.right > r.left && inter(r, &v.interest)),
            _ => true,
        };
        if hit {
            v.dirty = true;
            v.need_lum = true;
        }
    }
    let _ = f.Close();
}

/// Testo scuro (vero) o chiaro sopra il vetro di questa finestra; None se il vetro non c'è ancora.
pub fn dark_text(hwnd: HWND) -> Option<bool> {
    ST.with(|s| s.borrow().views.iter().find(|v| v.hwnd == hwnd.0 as isize).map(|v| v.dark_text))
}

/// Testo scuro sopra il vetro? Dalla luminosità dietro (col colore del vetro), con un margine
/// perché non cambi avanti e indietro.
fn decide(v: &View, c: &crate::cfg::Cfg) -> bool {
    let tint_a = if c.glass_tint_on { c.glass_tint_a.min(90) as f32 / 100.0 } else { 0.0 };
    let (tr, tg, tb) = crate::cfg::rgb3(c.glass_tint);
    let tl = 0.2126 * tr + 0.7152 * tg + 0.0722 * tb;
    let eff = v.lum * (1.0 - tint_a) + tl * tint_a;
    match c.glass_text {
        1 => false,
        2 => true,
        _ if !v.lum_known => false,
        _ if v.dark_text => eff > 0.50,
        _ => eff > 0.62,
    }
}

/// Rilegge la luminosità copiata (senza aspettare la scheda video, senza ridisegnare).
/// Some(true): il testo cambia colore, vanno ridisegnati vetro e resto. Some(false): niente.
/// None: non ancora pronta, richiamare fra poco. Se va rifatta la copia, vero in `copy`.
pub fn poll(hwnd: HWND) -> (Option<bool>, bool) {
    let c = crate::cfg::get();
    ST.with(|s| {
        let s = &mut *s.borrow_mut();
        let h = hwnd.0 as isize;
        let Some(v) = s.views.iter_mut().find(|v| v.hwnd == h) else { return (Some(false), false) };
        let copy = v.need_lum && v.stage_wait.is_none();
        let (Some((lw, lh, tries)), Some(st)) = (v.stage_wait, v.stage.clone()) else { return (Some(false), copy) };
        unsafe {
            let Ok(dev) = st.GetDevice() else { return (Some(false), false) };
            let Ok(ctx) = dev.GetImmediateContext() else { return (Some(false), false) };
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            if ctx.Map(&st, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut m)).is_err() {
                if tries > 1 {
                    v.stage_wait = Some((lw, lh, tries - 1));
                    return (None, false);
                }
                v.stage_wait = None;
                return (Some(false), false);
            }
            let mut sum = 0.0f32;
            for y in 0..lh {
                let row = std::slice::from_raw_parts((m.pData as *const u8).add((y * m.RowPitch) as usize), (lw * 4) as usize);
                for px in row.chunks_exact(4) {
                    sum += (0.0722 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.2126 * px[2] as f32) / 255.0;
                }
            }
            ctx.Unmap(&st, 0);
            v.lum = sum / (lw * lh).max(1) as f32;
            v.lum_known = true;
            v.stage_wait = None;
            let was = v.dark_text;
            v.dark_text = decide(v, &c);
            (Some(was != v.dark_text), v.need_lum)
        }
    })
}

/// Il vetro di questa finestra ha già uno sfondo da mostrare.
pub fn ready(hwnd: HWND) -> bool {
    ST.with(|s| {
        let s = s.borrow();
        s.views.iter().find(|v| v.hwnd == hwnd.0 as isize).is_some_and(|v| s.caps.iter().any(|c| c.hmon == v.hmon && c.have))
    })
}

/// Esito di un disegno del vetro.
pub struct Out {
    /// fra quanti ms chiamare `poll` (luminosità da rileggere o da ricopiare)
    pub retry: Option<u32>,
    /// il testo deve passare da chiaro a scuro o viceversa: va ridisegnato il resto
    pub dark_changed: bool,
}

/// Disegna e mostra il vetro nel suo strato (sotto il resto della finestra). None se non è
/// pronto: allora la finestra disegna lo sfondo pieno come sempre.
pub fn draw(g: &Gfx, hwnd: HWND, shapes: &[Shape], p: &Params) -> Option<Out> {
    let t_all = std::time::Instant::now();
    let r = draw_in(g, hwnd, shapes, p);
    let ms = t_all.elapsed().as_millis();
    if ms >= 20 && crate::testing_run() {
        crate::trace(&format!("vetro_lento{}", ms));
    }
    r
}

fn draw_in(g: &Gfx, hwnd: HWND, shapes: &[Shape], p: &Params) -> Option<Out> {
    let c = crate::cfg::get();
    unsafe {
        ST.with(|s| {
            let s = &mut *s.borrow_mut();
            if s.pipe_failed {
                return None;
            }
            let dkey = g.d3d.as_raw() as usize;
            if s.pipe.as_ref().map(|p| p.dev) != Some(dkey) {
                crate::trace("shader_inizio");
                s.pipe = make_pipe(&g.d3d);
                crate::trace("shader_fine");
                if s.pipe.is_none() {
                    s.pipe_failed = true;
                    return None;
                }
            }
            let h = hwnd.0 as isize;
            let State { caps, views, pipe, .. } = s;
            let pipe = pipe.as_ref()?;
            let v = views.iter_mut().find(|v| v.hwnd == h)?;
            let cap = caps.iter_mut().find(|c| c.hmon == v.hmon && c.have && c.dev == dkey)?;
            let (tex, srv, tw, th, levels) = cap.tex.clone()?;
            let ctx = g.d3d.GetImmediateContext().ok()?;
            let (rtv, bw, bh) = g.glass_target()?;

            // zona che conta (px dello schermo): forme + margine per la lente
            let mut ir = RECT { left: i32::MAX, top: i32::MAX, right: i32::MIN, bottom: i32::MIN };
            for sh in shapes.iter().take(MAX_SHAPES) {
                ir.left = ir.left.min((sh.x - 24.0) as i32);
                ir.top = ir.top.min((sh.y - 24.0) as i32);
                ir.right = ir.right.max((sh.x + sh.w + 24.0) as i32);
                ir.bottom = ir.bottom.max((sh.y + sh.h + 24.0) as i32);
            }
            if shapes.is_empty() {
                return None;
            }
            let ir = RECT { left: ir.left + v.origin.0, top: ir.top + v.origin.1, right: ir.right + v.origin.0, bottom: ir.bottom + v.origin.1 };
            let moved = ir != v.interest;
            v.interest = ir;

            let mut retry: Option<u32> = None;
            if cap.mips_dirty {
                ctx.GenerateMips(&srv);
                cap.mips_dirty = false;
            }
            // luminosità dietro (per il colore del testo): al massimo due copie al secondo
            let since = v.lum_t.map(|t| t.elapsed().as_millis() as u32).unwrap_or(u32::MAX);
            if v.stage_wait.is_none() && (v.need_lum || moved) && since < 450 && v.lum_known && !moved {
                retry = Some(460 - since);
            } else if v.stage_wait.is_none() && (v.need_lum || moved) {
                v.need_lum = false;
                v.lum_t = Some(std::time::Instant::now());
                // nuova copia piccola della zona (da una mipmap: la media la fa la scheda video)
                let mx = (ir.left - cap.rect.left).max(0) as u32;
                let my = (ir.top - cap.rect.top).max(0) as u32;
                let mr = ((ir.right - cap.rect.left).max(0) as u32).min(tw);
                let mb = ((ir.bottom - cap.rect.top).max(0) as u32).min(th);
                if mr > mx && mb > my {
                    let mut l = 0u32;
                    while l + 1 < levels && (((mr - mx) >> l) > LUM_N || ((mb - my) >> l) > LUM_N) {
                        l += 1;
                    }
                    let lw = (tw >> l).max(1);
                    let lh = (th >> l).max(1);
                    let bx = D3D11_BOX { left: (mx >> l).min(lw - 1), top: (my >> l).min(lh - 1), front: 0, right: (mr >> l).clamp((mx >> l).min(lw - 1) + 1, lw), bottom: (mb >> l).clamp((my >> l).min(lh - 1) + 1, lh), back: 1 };
                    if v.stage_dev != dkey {
                        // dispositivo grafico rifatto: la copia per la luminosità va ricreata
                        v.stage = None;
                        v.stage_wait = None;
                        v.stage_dev = dkey;
                    }
                    if v.stage.is_none() {
                        let sd = D3D11_TEXTURE2D_DESC {
                            Width: LUM_N,
                            Height: LUM_N,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Usage: D3D11_USAGE_STAGING,
                            BindFlags: 0,
                            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                            MiscFlags: 0,
                        };
                        let mut t = None;
                        let _ = g.d3d.CreateTexture2D(&sd, None, Some(&mut t));
                        v.stage = t;
                    }
                    if let Some(st) = v.stage.as_ref() {
                        ctx.CopySubresourceRegion(st, 0, 0, 0, 0, &tex, l, Some(&bx));
                        v.stage_wait = Some(((bx.right - bx.left).min(LUM_N), (bx.bottom - bx.top).min(LUM_N), 8));
                        retry = Some(30);
                    }
                }
            }

            // testo chiaro o scuro
            let was_dark = v.dark_text;
            v.dark_text = decide(v, &c);
            let tint_a = if c.glass_tint_on { c.glass_tint_a.min(90) as f32 / 100.0 } else { 0.0 };
            let (tr, tg, tb) = crate::cfg::rgb3(c.glass_tint);

            // costanti
            let sc = p.scale;
            let lens = [0.6f32, 1.0, 1.5][c.glass_lens.min(2) as usize] * (1.0 + 0.45 * p.press + 0.25 * p.motion);
            let blur = [1.6f32, 2.6, 3.6][c.glass_blur.min(2) as usize] + sc.max(1.0).log2();
            let mut k = Consts::default();
            let n = shapes.len().min(MAX_SHAPES);
            for (i, sh) in shapes.iter().take(n).enumerate() {
                k.rect[i] = [sh.x, sh.y, sh.x + sh.w, sh.y + sh.h];
                k.rad[i] = [sh.r, 0.0, 0.0, 0.0];
            }
            k.tint = [tr, tg, tb, tint_a];
            k.p0 = [n as f32, blur, 11.0 * sc * lens, 15.0 * sc * lens.sqrt()];
            let (lx, ly, lon) = match p.light {
                Some((x, y)) => (x, y, 1.0),
                None => (0.0, 0.0, 0.0),
            };
            k.p1 = [lx, ly, lon, p.opacity.clamp(0.0, 1.0)];
            k.p2 = [if v.dark_text { 1.0 } else { 0.0 }, 1.0, 9.0 * sc, 1.3 * sc * lens];
            let off = (v.origin.0 - cap.rect.left, v.origin.1 - cap.rect.top);
            k.p3 = [1.0 / tw as f32, 1.0 / th as f32, off.0 as f32, off.1 as f32];
            k.p4 = [sc, 1.0 + 0.3 * p.press, 1.0 + 0.5 * p.motion, 0.0];
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            if ctx.Map(&pipe.cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m)).is_err() {
                return None;
            }
            std::ptr::write(m.pData as *mut Consts, k);
            ctx.Unmap(&pipe.cb, 0);

            // disegno: un triangolo che copre la finestra, lo shader fa il resto
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: bw as f32, Height: bh as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            ctx.RSSetState(None);
            ctx.OMSetBlendState(None, None, 0xffff_ffff);
            ctx.OMSetDepthStencilState(None, 0);
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&pipe.vs, None);
            ctx.GSSetShader(None, None);
            ctx.PSSetShader(&pipe.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(pipe.cb.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(pipe.samp.clone())]));
            ctx.Draw(3, 0);
            // la texture torna libera per la prossima copia
            ctx.PSSetShaderResources(0, Some(&[None]));
            ctx.OMSetRenderTargets(None, None);
            let tp = std::time::Instant::now();
            g.glass_present();
            if tp.elapsed().as_millis() >= 20 && crate::testing_run() {
                crate::trace(&format!("present_lento{}", tp.elapsed().as_millis()));
            }
            v.shown_t = Some(std::time::Instant::now());
            if p.light.is_some() || p.press > 0.0 || p.motion > 0.01 {
                s.fast_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(1500));
            }
            Some(Out { retry, dark_changed: was_dark != v.dark_text })
        })
    }
}

/// Quante catture sono accese (per le prove).
pub fn debug() -> String {
    ST.with(|s| {
        let s = s.borrow();
        format!("caps={} views={} snaps={} pipe={} failed={} lum={:?}", s.caps.len(), s.views.len(), SNAPS.load(Ordering::Relaxed), s.pipe.is_some(), s.pipe_failed, s.views.iter().map(|v| (v.lum, v.dark_text, s.caps.iter().any(|c| c.hmon == v.hmon && c.have))).collect::<Vec<_>>())
    })
}

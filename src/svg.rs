//! Icone vettoriali (le stesse del widget Seelen, viewBox 24x24) trasformate in geometrie Direct2D.

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ic {
    Wifi,
    Ethernet,
    Offline,
    Keyboard,
    Play,
    Pause,
    Next,
    Prev,
    Volume,
    Muted,
    Battery,
    Charging,
    Chevron,
    Bluetooth,
    Headphones,
    Phone,
    Mic,
    Music,
    Computer,
    Mouse,
    WinLogo,
    ShowDesktop,
    Check,
    Shield,
    User,
    Users,
    Gear,
    Info,
    Pill,
    Taskbar,
    Sun,
    Moon,
    Cloud,
    PartlyCloudy,
    Rain,
    Snow,
    Storm,
    Fog,
    Timer,
    Cpu,
    Stop,
    Close,
    Search,
    Pen,
    /// soundboard: onda sonora
    Pad,
    Clip,
    Marker,
    Eraser,
    Undo,
    Trash,
    Shuffle,
    Repeat,
    RepeatOne,
    Palette,
    Back,
    Lock,
    Apps,
    Translate,
    Refresh,
    Swap,
    Copy,
}

pub fn path(i: Ic) -> &'static str {
    match i {
        Ic::Wifi => "M12 18.5a1.5 1.5 0 1 1 0 3 1.5 1.5 0 0 1 0-3zM12 13c2.1 0 4 .8 5.4 2.2l-1.4 1.4A5.6 5.6 0 0 0 12 15c-1.5 0-2.9.6-4 1.6l-1.4-1.4A7.6 7.6 0 0 1 12 13zm0-4.5c3.4 0 6.5 1.3 8.8 3.6l-1.4 1.4A10.4 10.4 0 0 0 12 10.5c-2.9 0-5.5 1.1-7.4 3l-1.4-1.4A12.4 12.4 0 0 1 12 8.5zM12 4c4.6 0 8.8 1.8 11.9 4.8l-1.4 1.4A14.9 14.9 0 0 0 12 6 14.9 14.9 0 0 0 1.5 10.2L.1 8.8A16.9 16.9 0 0 1 12 4z",
        // rete via cavo: un nodo collegato a due
        Ic::Ethernet => "M9.5 2.5h5A1.5 1.5 0 0 1 16 4v4a1.5 1.5 0 0 1-1.5 1.5h-5A1.5 1.5 0 0 1 8 8V4a1.5 1.5 0 0 1 1.5-1.5zM10 4.5v3h4v-3zM11.25 9.5h1.5V12H19v3h-1.5v-1.5h-11V15H5v-3h6.25zM4 15h4a1.5 1.5 0 0 1 1.5 1.5V20A1.5 1.5 0 0 1 8 21.5H4A1.5 1.5 0 0 1 2.5 20v-3.5A1.5 1.5 0 0 1 4 15zM4.5 17v3h3v-3zM16 15h4a1.5 1.5 0 0 1 1.5 1.5V20a1.5 1.5 0 0 1-1.5 1.5h-4a1.5 1.5 0 0 1-1.5-1.5v-3.5A1.5 1.5 0 0 1 16 15zM16.5 17v3h3v-3z",
        Ic::Back => "M15.4 5.4 14 4l-8 8 8 8 1.4-1.4L8.8 12z",
        Ic::Lock => "M12 2a5 5 0 0 0-5 5v3H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8a2 2 0 0 0-2-2h-1V7a5 5 0 0 0-5-5zm-3 8V7a3 3 0 0 1 6 0v3H9z",
        Ic::Apps => "M5 3.5h4.5A1.5 1.5 0 0 1 11 5v4.5A1.5 1.5 0 0 1 9.5 11H5a1.5 1.5 0 0 1-1.5-1.5V5A1.5 1.5 0 0 1 5 3.5zM14.5 3.5H19A1.5 1.5 0 0 1 20.5 5v4.5A1.5 1.5 0 0 1 19 11h-4.5A1.5 1.5 0 0 1 13 9.5V5a1.5 1.5 0 0 1 1.5-1.5zM5 13h4.5a1.5 1.5 0 0 1 1.5 1.5V19a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 19v-4.5A1.5 1.5 0 0 1 5 13zM14.5 13H19a1.5 1.5 0 0 1 1.5 1.5V19a1.5 1.5 0 0 1-1.5 1.5h-4.5A1.5 1.5 0 0 1 13 19v-4.5a1.5 1.5 0 0 1 1.5-1.5z",
        Ic::Translate => "M12.87 15.07l-2.54-2.51.03-.03c1.74-1.94 2.98-4.17 3.71-6.53H17V4h-7V2H8v2H1v1.99h11.17C11.5 7.92 10.44 9.75 9 11.35 8.07 10.32 7.3 9.19 6.69 8h-2c.73 1.63 1.73 3.17 2.98 4.56l-5.09 5.02L4 19l5-5 3.11 3.11.76-2.04zM18.5 10h-2L12 22h2l1.12-3h4.75L21 22h2l-4.5-12zm-2.62 7l1.62-4.33L19.12 17h-3.24z",
        Ic::Refresh => "M17.65 6.35A7.96 7.96 0 0 0 12 4c-4.42 0-7.99 3.58-7.99 8s3.57 8 7.99 8c3.73 0 6.84-2.55 7.73-6h-2.08A5.99 5.99 0 0 1 12 18c-3.31 0-6-2.69-6-6s2.69-6 6-6c1.66 0 3.14.69 4.22 1.78L13 11h7V4l-2.35 2.35z",
        Ic::Swap => "M6.99 11 3 15l3.99 4v-3H14v-2H6.99v-3zM21 9l-3.99-4v3H10v2h7.01v3L21 9z",
        Ic::Copy => "M16 1H4c-1.1 0-2 .9-2 2v14h2V3h12V1zm3 4H8c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h11c1.1 0 2-.9 2-2V7c0-1.1-.9-2-2-2zm0 16H8V7h11v14z",
        Ic::Offline => "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 2a8 8 0 0 1 6.3 12.9L7.1 5.7A8 8 0 0 1 12 4zM5.7 7.1l11.2 11.2A8 8 0 0 1 5.7 7.1z",
        Ic::Keyboard => "M3 6h18a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1zm1 2v8h16V8H4zm2 1h2v2H6V9zm3 0h2v2H9V9zm3 0h2v2h-2V9zm3 0h2v2h-2V9zm-9 3h2v2H6v-2zm3 0h6v2H9v-2zm7 0h2v2h-2v-2z",
        Ic::Play => "M8 5.5v13a1 1 0 0 0 1.5.86l11-6.5a1 1 0 0 0 0-1.72l-11-6.5A1 1 0 0 0 8 5.5z",
        Ic::Pause => "M6.5 5h4v14h-4zM13.5 5h4v14h-4z",
        Ic::Next => "M5 6.2v11.6a.8.8 0 0 0 1.2.7L15 13v5h2V6h-2v5L6.2 5.5A.8.8 0 0 0 5 6.2z",
        Ic::Prev => "M19 6.2v11.6a.8.8 0 0 1-1.2.7L9 13v5H7V6h2v5l8.8-5.5a.8.8 0 0 1 1.2.7z",
        Ic::Volume => "M4 9h4l5-4v14l-5-4H4V9zm12.5 3a4.5 4.5 0 0 0-2.5-4v8a4.5 4.5 0 0 0 2.5-4zM14 3.2v2.1a7 7 0 0 1 0 13.4v2.1a9 9 0 0 0 0-17.6z",
        Ic::Muted => "M4 9h4l5-4v14l-5-4H4V9zm12.3.7 1.4-1.4 2.1 2.1 2.1-2.1 1.4 1.4-2.1 2.1 2.1 2.1-1.4 1.4-2.1-2.1-2.1 2.1-1.4-1.4 2.1-2.1-2.1-2.1z",
        Ic::Battery => "M3 7h15a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1zm1 2v6h13V9H4zm16 1h2v4h-2z",
        Ic::Charging => "M13 2 4 14h6l-1 8 9-12h-6l1-8z",
        Ic::Chevron => "M6.4 8.6 12 14.2l5.6-5.6L19 10l-7 7-7-7z",
        Ic::Bluetooth => "M17.7 7.7 12 2h-1v7.6L6.4 5 5 6.4l5.6 5.6L5 17.6 6.4 19l4.6-4.6V22h1l5.7-5.7-4.3-4.3 4.3-4.3zM13 5.8l1.9 1.9L13 9.6V5.8zm1.9 10.5L13 18.2v-3.8l1.9 1.9z",
        Ic::Headphones => "M12 3a9 9 0 0 0-9 9v7a2 2 0 0 0 2 2h3v-8H5v-1a7 7 0 0 1 14 0v1h-3v8h3a2 2 0 0 0 2-2v-7a9 9 0 0 0-9-9z",
        Ic::Phone => "M16 1H8a3 3 0 0 0-3 3v16a3 3 0 0 0 3 3h8a3 3 0 0 0 3-3V4a3 3 0 0 0-3-3zm-4 21a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm5-4H7V4h10v14z",
        Ic::Mic => "M12 14a3 3 0 0 0 3-3V5a3 3 0 0 0-6 0v6a3 3 0 0 0 3 3zm5-3a5 5 0 0 1-10 0H5a7 7 0 0 0 6 6.9V21h2v-3.1a7 7 0 0 0 6-6.9h-2z",
        Ic::Music => "M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6z",
        Ic::Computer => "M4 5h16a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1h-6v2h3v2H7v-2h3v-2H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zm1 2v8h14V7H5z",
        Ic::Sun => "M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10zM11 1h2v3h-2zM11 20h2v3h-2zM1 11h3v2H1zM20 11h3v2h-3zM4.2 5.6l1.4-1.4 2.1 2.1-1.4 1.4zM16.3 17.7l1.4-1.4 2.1 2.1-1.4 1.4zM4.2 18.4l2.1-2.1 1.4 1.4-2.1 2.1zM16.3 6.3l2.1-2.1 1.4 1.4-2.1 2.1z",
        Ic::Moon => "M14.5 2.5A9.5 9.5 0 1 0 21.5 15 7.5 7.5 0 0 1 14.5 2.5z",
        Ic::Cloud => "M7 19h10.5a4.5 4.5 0 0 0 .6-8.96A6 6 0 0 0 6.6 9.1 5 5 0 0 0 7 19z",
        Ic::PartlyCloudy => "M8.5 3a4.5 4.5 0 0 0-4.3 5.8A5.5 5.5 0 0 1 9.6 7.2 6.5 6.5 0 0 1 12.9 5 4.5 4.5 0 0 0 8.5 3zM8.5 20h9a4 4 0 0 0 .5-7.97A5.5 5.5 0 0 0 7.6 10.6 4.7 4.7 0 0 0 8.5 20z",
        Ic::Rain => "M7 15h10.5a4 4 0 0 0 .5-7.97A5.5 5.5 0 0 0 6.6 6.6 4.2 4.2 0 0 0 7 15zM8 17h1.6l-1 4H7zM12 17h1.6l-1 4H11zM16 17h1.6l-1 4H15z",
        Ic::Snow => "M7 14h10.5a4 4 0 0 0 .5-7.97A5.5 5.5 0 0 0 6.6 5.6 4.2 4.2 0 0 0 7 14zM8 17a1.2 1.2 0 1 0 0 2.4A1.2 1.2 0 0 0 8 17zm4 2a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 0 0 0-2.4zm4-2a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 0 0 0-2.4z",
        Ic::Storm => "M7 14h10.5a4 4 0 0 0 .5-7.97A5.5 5.5 0 0 0 6.6 5.6 4.2 4.2 0 0 0 7 14zM12.5 15 9 19.5h2.5L10.5 23l4-5h-2.5l1.2-3z",
        Ic::Fog => "M4 8h16v2H4zm2 4h14v2H6zm-2 4h14v2H4z",
        Ic::Timer => "M9 1h6v2H9zM12 4a9 9 0 1 0 0 18 9 9 0 0 0 0-18zm0 2a7 7 0 1 1 0 14 7 7 0 0 1 0-14zm-1 2v5.4l3.8 3.8 1.4-1.4-3.2-3.2V8zM18.4 5.2l1.4-1.4 1.8 1.8-1.4 1.4z",
        Ic::Cpu => "M9 2h2v2h2V2h2v2h1a2 2 0 0 1 2 2v1h2v2h-2v2h2v2h-2v2h2v2h-2v1a2 2 0 0 1-2 2h-1v2h-2v-2h-2v2H9v-2H8a2 2 0 0 1-2-2v-1H4v-2h2v-2H4v-2h2V9H4V7h2V6a2 2 0 0 1 2-2h1zm0 6v8h6V8z",
        Ic::Stop => "M6 6h12v12H6z",
        Ic::Search => "M10 3a7 7 0 1 0 4.2 12.6l5.1 5.1 1.4-1.4-5.1-5.1A7 7 0 0 0 10 3zm0 2a5 5 0 1 1 0 10 5 5 0 0 1 0-10z",
        // onda sonora: barre di altezze diverse
        // clip: tasto "registra" (cerchio con punto pieno)
        Ic::Clip => "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 2a8 8 0 1 1 0 16 8 8 0 0 1 0-16zM12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10z",
        Ic::Pad => "M2.8 10.2a1.2 1.2 0 0 1 2.4 0V13.8a1.2 1.2 0 0 1-2.4 0zM6.8 6.7a1.2 1.2 0 0 1 2.4 0V17.3a1.2 1.2 0 0 1-2.4 0zM10.8 3.7a1.2 1.2 0 0 1 2.4 0V20.3a1.2 1.2 0 0 1-2.4 0zM14.8 6.7a1.2 1.2 0 0 1 2.4 0V17.3a1.2 1.2 0 0 1-2.4 0zM18.8 10.2a1.2 1.2 0 0 1 2.4 0V13.8a1.2 1.2 0 0 1-2.4 0z",
        Ic::Pen => "M16.8 2.6a2 2 0 0 1 2.8 0l1.8 1.8a2 2 0 0 1 0 2.8L9 19.6 3 21l1.4-6zM15.4 6.8 6.2 16l-.7 2.5 2.5-.7 9.2-9.2z",
        Ic::Marker => "M15.5 2.2l6.3 6.3-9.6 9.6H8.6L5.9 15.4V11.8zM4.6 17.2l2.2 2.2L5.4 21H2z",
        Ic::Eraser => "M14.6 3.1a2 2 0 0 1 2.8 0l4.5 4.5a2 2 0 0 1 0 2.8L12.3 20H21v2H8.6l-5.5-5.5a2 2 0 0 1 0-2.8zM9 11.6l-4.5 4.5 4 4h1.7l3.3-3.3z",
        Ic::Undo => "M9 4 3 9.5 9 15v-4h5.5a4.5 4.5 0 0 1 0 9H11v2h3.5a6.5 6.5 0 0 0 0-13H9z",
        Ic::Trash => "M9 2h6l1 2h4v2H4V4h4zM5.5 7.5h13L17.5 22h-11zM9 10v9.5h1.6V10zm4.4 0v9.5H15V10z",
        Ic::Shuffle => "M10.59 9.17 5.41 4 4 5.41l5.17 5.17 1.42-1.41zM14.5 4l2.04 2.04L4 18.59 5.41 20 17.96 7.46 20 9.5V4h-5.5zm.33 9.41-1.41 1.41 3.13 3.13L14.5 20H20v-5.5l-2.04 2.04-3.13-3.13z",
        Ic::Repeat => "M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4z",
        Ic::RepeatOne => "M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4zm-4-2V9h-1l-2 1v1h1.5v4H13z",
        Ic::Palette => "M12 3a9 9 0 0 0 0 18c.83 0 1.5-.67 1.5-1.5 0-.39-.15-.74-.39-1.01-.23-.26-.38-.61-.38-.99 0-.83.67-1.5 1.5-1.5H16c2.76 0 5-2.24 5-5 0-4.42-4.03-8-9-8zm-5.5 9a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm3-4a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm5 0a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3zm3 4a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3z",
        Ic::Close => "M6.4 5 12 10.6 17.6 5 19 6.4 13.4 12 19 17.6 17.6 19 12 13.4 6.4 19 5 17.6 10.6 12 5 6.4z",
        Ic::Check => "M9 16.2 4.8 12l-1.4 1.4L9 19 21 7l-1.4-1.4z",
        Ic::Shield => "M12 2 4 5v6c0 5 3.4 9.7 8 11 4.6-1.3 8-6 8-11V5z",
        Ic::User => "M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8zm0 2c-3.3 0-8 1.7-8 5v1h16v-1c0-3.3-4.7-5-8-5z",
        Ic::Users => "M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7zm7.5 0a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM9 13c-3 0-7 1.5-7 4.5V20h14v-2.5C16 14.5 12 13 9 13zm7.5 0c-.5 0-1 0-1.6.1 1.4.9 2.6 2.4 2.6 4.4V20H23v-2.5c0-3-3.5-4.5-6.5-4.5z",
        Ic::Gear => "M19.4 13a7.5 7.5 0 0 0 0-2l2.1-1.6-2-3.5-2.5 1a7.4 7.4 0 0 0-1.7-1L15 3.3h-4l-.4 2.6a7.4 7.4 0 0 0-1.7 1l-2.5-1-2 3.5L6.6 11a7.5 7.5 0 0 0 0 2l-2.1 1.6 2 3.5 2.5-1c.5.4 1.1.7 1.7 1l.4 2.6h4l.4-2.6c.6-.3 1.2-.6 1.7-1l2.5 1 2-3.5zM12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7z",
        Ic::Info => "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm-1 15v-6h2v6zm0-8V7h2v2z",
        Ic::Pill => "M7 7h10a5 5 0 0 1 0 10H7A5 5 0 0 1 7 7z",
        Ic::Taskbar => "M3 14h18a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1zm2 2.5v2.5h2.5v-2.5zm4.5 0v2.5H12v-2.5zm4.5 0v2.5h2.5v-2.5zM6 3h12v8H6z",
        Ic::WinLogo => "M3 3h8.4v8.4H3zM12.6 3H21v8.4h-8.4zM3 12.6h8.4V21H3zM12.6 12.6H21V21h-8.4z",
        Ic::ShowDesktop => "M3 4h18a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zm1 2v8h16V6H4zM2 18h20v2H2z",
        Ic::Mouse => "M12 2a6 6 0 0 0-6 6v8a6 6 0 0 0 12 0V8a6 6 0 0 0-6-6zm-1 2.1V9H8.1A4 4 0 0 1 11 4.1zm2 0A4 4 0 0 1 15.9 9H13V4.1zM8 11h8v5a4 4 0 0 1-8 0v-5z",
    }
}

struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Lexer<'a> {
    fn skip(&mut self) {
        while self.i < self.s.len() && (self.s[self.i] == b' ' || self.s[self.i] == b',' || self.s[self.i] == b'\n' || self.s[self.i] == b'\t') {
            self.i += 1;
        }
    }
    fn cmd(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() {
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }
    fn has_num(&mut self) -> bool {
        self.skip();
        matches!(self.s.get(self.i), Some(c) if c.is_ascii_digit() || *c == b'.' || *c == b'-' || *c == b'+')
    }
    fn num(&mut self) -> f32 {
        self.skip();
        let start = self.i;
        if matches!(self.s.get(self.i), Some(b'-') | Some(b'+')) {
            self.i += 1;
        }
        let mut dot = false;
        while let Some(&c) = self.s.get(self.i) {
            if c.is_ascii_digit() {
                self.i += 1;
            } else if c == b'.' && !dot {
                dot = true;
                self.i += 1;
            } else if (c == b'e' || c == b'E') && self.i > start {
                self.i += 1;
                if matches!(self.s.get(self.i), Some(b'-') | Some(b'+')) {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.s[start..self.i]).ok().and_then(|t| t.parse().ok()).unwrap_or(0.0)
    }
    fn flag(&mut self) -> bool {
        self.skip();
        let c = self.s.get(self.i).copied().unwrap_or(b'0');
        self.i += 1;
        c == b'1'
    }
}

fn p(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

/// Costruisce la geometria di un percorso SVG (riempimento "nonzero", come nel browser).
pub fn geometry(f: &ID2D1Factory1, d: &str) -> Option<ID2D1PathGeometry1> {
    unsafe {
        let g = f.CreatePathGeometry().ok()?;
        let sink = g.Open().ok()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        let mut lx = Lexer { s: d.as_bytes(), i: 0 };
        let (mut cx, mut cy) = (0.0f32, 0.0f32);
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        let (mut px, mut py) = (0.0f32, 0.0f32); // ultimo punto di controllo (per S/T)
        let mut open = false;
        let mut last = b' ';
        let mut cur: Option<u8> = None;
        loop {
            let c = match lx.cmd() {
                Some(c) => c,
                None => {
                    if lx.has_num() {
                        match cur {
                            // dopo M, le coppie seguenti sono linee
                            Some(b'M') => b'L',
                            Some(b'm') => b'l',
                            Some(c) => c,
                            None => break,
                        }
                    } else {
                        break;
                    }
                }
            };
            let rel = c.is_ascii_lowercase();
            let (ox, oy) = if rel { (cx, cy) } else { (0.0, 0.0) };
            match c.to_ascii_uppercase() {
                b'M' => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    cx = ox + lx.num();
                    cy = oy + lx.num();
                    sx = cx;
                    sy = cy;
                    sink.BeginFigure(p(cx, cy), D2D1_FIGURE_BEGIN_FILLED);
                    open = true;
                    px = cx;
                    py = cy;
                }
                b'L' => {
                    cx = ox + lx.num();
                    cy = oy + lx.num();
                    sink.AddLine(p(cx, cy));
                    px = cx;
                    py = cy;
                }
                b'H' => {
                    cx = if rel { cx + lx.num() } else { lx.num() };
                    sink.AddLine(p(cx, cy));
                    px = cx;
                    py = cy;
                }
                b'V' => {
                    cy = if rel { cy + lx.num() } else { lx.num() };
                    sink.AddLine(p(cx, cy));
                    px = cx;
                    py = cy;
                }
                b'C' => {
                    let x1 = ox + lx.num();
                    let y1 = oy + lx.num();
                    let x2 = ox + lx.num();
                    let y2 = oy + lx.num();
                    cx = ox + lx.num();
                    cy = oy + lx.num();
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(x1, y1), point2: p(x2, y2), point3: p(cx, cy) });
                    px = x2;
                    py = y2;
                }
                b'S' => {
                    let (x1, y1) = if matches!(last.to_ascii_uppercase(), b'C' | b'S') { (2.0 * cx - px, 2.0 * cy - py) } else { (cx, cy) };
                    let x2 = ox + lx.num();
                    let y2 = oy + lx.num();
                    cx = ox + lx.num();
                    cy = oy + lx.num();
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(x1, y1), point2: p(x2, y2), point3: p(cx, cy) });
                    px = x2;
                    py = y2;
                }
                b'Q' => {
                    let x1 = ox + lx.num();
                    let y1 = oy + lx.num();
                    cx = ox + lx.num();
                    cy = oy + lx.num();
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: p(x1, y1), point2: p(cx, cy) });
                    px = x1;
                    py = y1;
                }
                b'T' => {
                    let (x1, y1) = if matches!(last.to_ascii_uppercase(), b'Q' | b'T') { (2.0 * cx - px, 2.0 * cy - py) } else { (cx, cy) };
                    cx = ox + lx.num();
                    cy = oy + lx.num();
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: p(x1, y1), point2: p(cx, cy) });
                    px = x1;
                    py = y1;
                }
                b'A' => {
                    let rx = lx.num();
                    let ry = lx.num();
                    let rot = lx.num();
                    let large = lx.flag();
                    let sweep = lx.flag();
                    cx = ox + lx.num();
                    cy = oy + lx.num();
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: p(cx, cy),
                        size: D2D_SIZE_F { width: rx, height: ry },
                        rotationAngle: rot,
                        sweepDirection: if sweep { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                        arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                    });
                    px = cx;
                    py = cy;
                }
                b'Z' => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        open = false;
                    }
                    cx = sx;
                    cy = sy;
                    px = cx;
                    py = cy;
                    // un comando dopo Z che non sia M riparte dal punto iniziale
                    if lx.has_num() {
                        break;
                    }
                }
                _ => break,
            }
            last = c;
            cur = Some(c);
            // una nuova figura implicita dopo Z (es. "z" seguito da "l"): riapriamo
            if !open {
                let save = lx.i;
                if let Some(n) = lx.cmd() {
                    if n.to_ascii_uppercase() != b'M' {
                        sink.BeginFigure(p(cx, cy), D2D1_FIGURE_BEGIN_FILLED);
                        open = true;
                    }
                }
                lx.i = save;
            }
        }
        if open {
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        sink.Close().ok()?;
        Some(g)
    }
}

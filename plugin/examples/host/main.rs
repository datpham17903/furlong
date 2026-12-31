//! A stand-in for the game and Hachimi Edge, to test the DLL without either.
//!
//! `host.exe <furlong.dll> <folder with race files> <output folder> [part]`
//!
//! The parts are `record`, `overlay` and `window`. All of them run without one.
//! `look` has to be asked for: nothing can be hooked there.
//!
//! It loads the plugin the way Hachimi Edge does, draws a simple picture with
//! state that is set only once (so that anything the plugin fails to restore
//! shows), sends input, and compares pictures. Races are played by a stand-in for
//! Unity, and the files that the plugin saves are compared with the originals.
#![cfg_attr(not(windows), allow(unused))]

#[cfg(windows)]
mod unity;

#[cfg(windows)]
fn main() {
    host::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This only runs on Windows or Wine.");
}

#[cfg(windows)]
mod host {
    use std::ffi::{c_char, c_void, CStr};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use furlong_core::json::parse_race_file;
    use furlong_core::race::Race;
    use serde_json::Value;

    use crate::unity::{self, Source};

    use windows::core::{s, w, Interface, HSTRING};
    use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Direct3D::*;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    type Present = unsafe extern "C" fn(*mut c_void, *mut c_void);
    type Menu = extern "C" fn(*mut c_void);
    type Ready = unsafe extern "C" fn(*mut c_void);

    static READY: Mutex<Vec<Ready>> = Mutex::new(Vec::new());

    static PRESENT: Mutex<Vec<Present>> = Mutex::new(Vec::new());
    static MENU: Mutex<Vec<Menu>> = Mutex::new(Vec::new());
    static NOTICES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static BASE_DIR: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    /// Input messages that reached the game.
    static GAME: Mutex<Vec<u32>> = Mutex::new(Vec::new());

    unsafe extern "C" fn log(level: i32, target: *const c_char, message: *const c_char) {
        let text = CStr::from_ptr(message).to_string_lossy().into_owned();
        println!("  log {level} [{}] {text}", CStr::from_ptr(target).to_string_lossy());
        if level == 1 {
            ERRORS.lock().unwrap().push(text);
        }
    }
    unsafe extern "C" fn notify(message: *const c_char) -> bool {
        NOTICES.lock().unwrap().push(CStr::from_ptr(message).to_string_lossy().into_owned());
        true
    }
    unsafe extern "C" fn base_dir() -> *const c_char {
        BASE_DIR.lock().unwrap().as_ptr().cast()
    }
    unsafe extern "C" fn menu_item(_: *const c_char, f: Option<Menu>, _: *mut c_void) -> bool {
        MENU.lock().unwrap().extend(f);
        true
    }
    unsafe extern "C" fn on_present(f: Option<Present>, _: *mut c_void) -> bool {
        PRESENT.lock().unwrap().extend(f);
        true
    }
    unsafe extern "C" fn on_ready(f: Option<Ready>, _: *mut c_void) -> bool {
        READY.lock().unwrap().extend(f);
        true
    }
    extern "C" fn get_api(name: *const c_char) -> *mut c_void {
        match unsafe { CStr::from_ptr(name) }.to_str().unwrap() {
            "log" => log as *mut c_void,
            "gui_show_notification" => notify as *mut c_void,
            "hachimi_get_base_dir" => base_dir as *mut c_void,
            "gui_register_menu_item" => menu_item as *mut c_void,
            "hachimi_register_present_callback" => on_present as *mut c_void,
            "hachimi_register_on_game_initialized" => on_ready as *mut c_void,
            "hachimi_instance" => unity::instance as *mut c_void,
            "hachimi_get_interceptor" => unity::interceptor as *mut c_void,
            "interceptor_hook" => unity::hook as *mut c_void,
            "il2cpp_resolve_symbol" => unity::resolve_symbol as *mut c_void,
            "il2cpp_get_assembly_image" => unity::assembly as *mut c_void,
            _ => std::ptr::null_mut(),
        }
    }

    unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if matches!(m, WM_KEYDOWN | WM_KEYUP | WM_CHAR | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL) {
            GAME.lock().unwrap().push(m);
        }
        DefWindowProcW(h, m, w, l)
    }

    struct Game {
        window: HWND,
        context: ID3D11DeviceContext,
        chain: IDXGISwapChain,
        device: ID3D11Device,
        target: Option<ID3D11RenderTargetView>,
        size: [u32; 2],
        failed: bool,
    }

    impl Game {
        fn new(size: [u32; 2]) -> Self {
            unsafe {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    lpszClassName: w!("UnityWndClass"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let window = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("UnityWndClass"),
                    w!("Test game"),
                    WS_POPUP | WS_VISIBLE,
                    0,
                    0,
                    size[0] as i32,
                    size[1] as i32,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let desc = DXGI_SWAP_CHAIN_DESC {
                    BufferDesc: DXGI_MODE_DESC {
                        Width: size[0],
                        Height: size[1],
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        ..Default::default()
                    },
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    OutputWindow: window,
                    Windowed: true.into(),
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    ..Default::default()
                };
                let (mut chain, mut device, mut context) = (None, None, None);
                D3D11CreateDeviceAndSwapChain(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_FLAG(0),
                    None,
                    D3D11_SDK_VERSION,
                    Some(&desc),
                    Some(&mut chain),
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .unwrap();
                let _ = SetForegroundWindow(window);
                let mut game = Self {
                    window,
                    context: context.unwrap(),
                    chain: chain.unwrap(),
                    device: device.unwrap(),
                    target: None,
                    size,
                    failed: false,
                };
                game.set_state();
                game
            }
        }

        /// Sets the pipeline up once. Frames only clear and draw.
        fn set_state(&mut self) {
            unsafe {
                let (d, c) = (&self.device, &self.context);
                let picture: ID3D11Texture2D = self.chain.GetBuffer(0).unwrap();
                d.CreateRenderTargetView(&picture, None, Some(&mut self.target)).unwrap();
                let element = |name, format, offset| D3D11_INPUT_ELEMENT_DESC {
                    SemanticName: name,
                    Format: format,
                    AlignedByteOffset: offset,
                    ..Default::default()
                };
                let vertex_code = include_bytes!("../../shaders/vs_egui.bin");
                let mut layout = None;
                d.CreateInputLayout(
                    &[
                        element(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, 0),
                        element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, 8),
                        element(s!("COLOR"), DXGI_FORMAT_R32G32B32A32_FLOAT, 16),
                    ],
                    vertex_code,
                    Some(&mut layout),
                )
                .unwrap();
                let (mut vs, mut ps) = (None, None);
                d.CreateVertexShader(vertex_code, None, Some(&mut vs)).unwrap();
                let pixel_code = include_bytes!("../../shaders/ps_egui.bin");
                d.CreatePixelShader(pixel_code, None, Some(&mut ps)).unwrap();
                #[rustfmt::skip]
                let vertices: [f32; 32] = [
                    -0.9, -0.9, 0.0, 1.0, 1.0, 0.2, 0.1, 1.0,
                     0.0,  0.9, 0.5, 0.0, 0.1, 1.0, 0.2, 1.0,
                     0.9, -0.9, 1.0, 1.0, 0.1, 0.2, 1.0, 1.0,
                     0.9,  0.9, 1.0, 0.0, 1.0, 1.0, 0.1, 1.0,
                ];
                let buffer = |bytes: *const c_void, size: usize, bind: D3D11_BIND_FLAG| {
                    let desc = D3D11_BUFFER_DESC {
                        ByteWidth: size as u32,
                        BindFlags: bind.0 as u32,
                        ..Default::default()
                    };
                    let data = D3D11_SUBRESOURCE_DATA { pSysMem: bytes, ..Default::default() };
                    let mut buffer = None;
                    d.CreateBuffer(&desc, Some(&data), Some(&mut buffer)).unwrap();
                    buffer
                };
                let vb = buffer(vertices.as_ptr().cast(), 128, D3D11_BIND_VERTEX_BUFFER);
                let indices: [u16; 4] = [0, 1, 2, 3];
                let ib = buffer(indices.as_ptr().cast(), 8, D3D11_BIND_INDEX_BUFFER);
                // A 2x2 checkerboard, so that a wrong texture or sampler shows.
                let texels = [0xffff_ffffu32, 0xff80_8080, 0xff80_8080, 0xffff_ffff];
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: 2,
                    Height: 2,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                };
                let data = D3D11_SUBRESOURCE_DATA {
                    pSysMem: texels.as_ptr().cast(),
                    SysMemPitch: 8,
                    ..Default::default()
                };
                let (mut texture, mut view, mut sampler) = (None, None, None);
                d.CreateTexture2D(&desc, Some(&data), Some(&mut texture)).unwrap();
                d.CreateShaderResourceView(&texture.unwrap(), None, Some(&mut view)).unwrap();
                let desc = D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_POINT,
                    AddressU: D3D11_TEXTURE_ADDRESS_WRAP,
                    AddressV: D3D11_TEXTURE_ADDRESS_WRAP,
                    AddressW: D3D11_TEXTURE_ADDRESS_WRAP,
                    ..Default::default()
                };
                d.CreateSamplerState(&desc, Some(&mut sampler)).unwrap();

                c.IASetInputLayout(&layout.unwrap());
                c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
                c.IASetVertexBuffers(0, 1, Some(&vb), Some(&32), Some(&0));
                c.IASetIndexBuffer(&ib.unwrap(), DXGI_FORMAT_R16_UINT, 0);
                c.VSSetShader(&vs.unwrap(), None);
                c.PSSetShader(&ps.unwrap(), None);
                c.PSSetSamplers(0, Some(&[sampler]));
                c.PSSetShaderResources(0, Some(&[view]));
                let desc = D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    ..Default::default()
                };
                let mut rasterizer = None;
                d.CreateRasterizerState(&desc, Some(&mut rasterizer)).unwrap();
                c.RSSetState(&rasterizer.unwrap());
                c.RSSetScissorRects(Some(&[RECT { left: 1, top: 2, right: 3, bottom: 4 }]));
                self.set_size_state();
            }
        }

        unsafe fn set_size_state(&self) {
            self.context.OMSetRenderTargets(Some(std::slice::from_ref(&self.target)), None);
            self.context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.size[0] as f32,
                Height: self.size[1] as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
        }

        /// What a game does when its window changes. Fails if anybody still
        /// holds on to the old picture.
        fn resize(&mut self, size: [u32; 2]) -> bool {
            unsafe {
                self.context.OMSetRenderTargets(None, None);
                self.target = None;
                let (w, h) = (size[0] as i32, size[1] as i32);
                SetWindowPos(self.window, None, 0, 0, w, h, SWP_NOZORDER).unwrap();
                let flags = DXGI_SWAP_CHAIN_FLAG(0);
                let result = self.chain.ResizeBuffers(0, size[0], size[1], DXGI_FORMAT_UNKNOWN, flags);
                self.size = size;
                let picture: ID3D11Texture2D = self.chain.GetBuffer(0).unwrap();
                self.device.CreateRenderTargetView(&picture, None, Some(&mut self.target)).unwrap();
                self.set_size_state();
                result.is_ok()
            }
        }

        fn frame(&self) {
            unsafe {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                let target = self.target.as_ref().unwrap();
                self.context.ClearRenderTargetView(target, &[0.2, 0.3, 0.25, 1.0]);
                // Flip chains unbind their target when presenting.
                self.context.OMSetRenderTargets(Some(std::slice::from_ref(&self.target)), None);
                self.context.DrawIndexed(4, 0, 0);
                for callback in PRESENT.lock().unwrap().iter() {
                    callback(self.chain.as_raw(), std::ptr::null_mut());
                }
            }
        }

        fn show(&self) {
            unsafe { self.chain.Present(0, DXGI_PRESENT(0)) }.ok().unwrap();
        }

        fn frames(&self, count: usize) {
            for _ in 0..count {
                self.frame();
                self.show();
                std::thread::sleep(Duration::from_millis(8));
            }
        }

        fn until(&self, what: &str, done: impl Fn() -> bool) {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}");
                self.frames(1);
            }
        }

        /// The picture as the player would see it, as RGBA.
        fn picture(&self) -> Vec<u8> {
            self.frame();
            unsafe {
                let picture: ID3D11Texture2D = self.chain.GetBuffer(0).unwrap();
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                picture.GetDesc(&mut desc);
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                let mut copy = None;
                self.device.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
                let copy = copy.unwrap();
                self.context.CopyResource(&copy, &picture);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
                let (width, height) = (desc.Width as usize, desc.Height as usize);
                let mut pixels = Vec::with_capacity(width * height * 4);
                for y in 0..height {
                    let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                    pixels.extend_from_slice(std::slice::from_raw_parts(row, width * 4));
                }
                self.context.Unmap(&copy, 0);
                self.show();
                pixels
            }
        }

        fn save(&self, path: PathBuf) {
            let mut pixels = self.picture();
            pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
            let file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
            let mut encoder = png::Encoder::new(file, self.size[0], self.size[1]);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
        }

        fn post(&self, message: u32, wparam: usize, lparam: isize) {
            unsafe { PostMessageW(Some(self.window), message, WPARAM(wparam), LPARAM(lparam)) }
                .unwrap();
        }

        fn key(&self, key: VIRTUAL_KEY) {
            self.post(WM_KEYDOWN, key.0 as usize, 1);
            self.frames(2);
            self.post(WM_KEYUP, key.0 as usize, 0xc000_0001);
            self.frames(4);
        }

        fn move_to(&self, x: i32, y: i32) {
            let mut at = POINT { x, y };
            unsafe {
                let _ = ClientToScreen(self.window, &mut at);
                SetCursorPos(at.x, at.y).unwrap();
            }
            self.frames(4);
        }

        fn click(&self, x: i32, y: i32) {
            self.move_to(x, y);
            let at = ((y << 16) | x) as isize;
            self.post(WM_LBUTTONDOWN, 1, at);
            self.frames(2);
            self.post(WM_LBUTTONUP, 0, at);
            self.frames(4);
        }

        fn check(&mut self, name: &str, good: bool) {
            println!("{} {name}", if good { "ok    " } else { "FAILED" });
            self.failed |= !good;
        }
    }

    fn game_messages() -> Vec<u32> {
        std::mem::take(&mut *GAME.lock().unwrap())
    }

    pub fn main() {
        let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
        let [dll, races, output, part @ ..] = &args[..] else { panic!("three arguments needed") };
        let part = part.first().map(|part| part.display().to_string());
        let hachimi = output.join("game").join("hachimi");
        let saved = output.join("Saved races").join("Room match");
        // Left over from the last run.
        let _ = std::fs::remove_dir_all(output.join("Saved races"));
        std::fs::create_dir_all(&hachimi).unwrap();
        std::fs::create_dir_all(&saved).unwrap();
        let settings = hachimi.join("furlong.json");
        let folder = saved.parent().unwrap().display().to_string();
        std::fs::write(&settings, serde_json::json!({ "race_folder": folder }).to_string()).unwrap();
        let copy = |from: &str, to: &str| {
            std::fs::copy(races.join(from), saved.join(to)).unwrap();
        };
        copy("act_18.json", "older race.json");
        *BASE_DIR.lock().unwrap() = format!("{}\0", hachimi.display()).into_bytes();

        let started = Instant::now();
        unsafe {
            let library = LoadLibraryW(&HSTRING::from(dll.as_path())).expect("the DLL loads");
            let init = GetProcAddress(library, s!("hachimi_init_v3")).expect("the entry point exists");
            type Init = extern "C" fn(extern "C" fn(*const c_char) -> *mut c_void, i32) -> i32;
            let init: Init = std::mem::transmute(init);
            assert_eq!(init(get_api, 3), 1, "the plugin starts");
        }
        println!("loaded in {:?}", started.elapsed());
        run(races, &saved, output, &settings, part.as_deref());
    }

    fn json(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    /// Everything that a race file says, except for what is left out on purpose.
    fn contents(path: &Path) -> Vec<String> {
        let text = std::fs::read_to_string(path).unwrap();
        let races = parse_race_file(&text, "race.json").unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let text = |mut race: Race| {
            race.writer_version = None;
            race.horses.iter_mut().for_each(|h| h.viewer_id = 0);
            format!("{race:?}")
        };
        races.into_iter().map(text).collect()
    }

    /// Plays races with the fake Unity and looks at the files.
    fn record(game: &mut Game, races: &Path, saved: &Path, output: &Path) {
        let saved = saved.parent().unwrap();
        let files = |folder: &str| -> Vec<PathBuf> {
            let files = std::fs::read_dir(saved.join(folder)).into_iter().flatten().flatten();
            let files = files.map(|f| f.path()).filter(|f| !f.ends_with("older race.json"));
            files.filter(|f| f.extension().is_some_and(|e| e == "json")).collect()
        };
        let count = |folder: &str| files(folder).len();
        let only = |folder: &str| files(folder).remove(0);
        let original = output.join("original.json");
        let mut career = json(&races.join("act_18.json"));
        // The samples have the same ids, which are unique in the game.
        for runner in career["<RaceHorse>k__BackingField"].as_array_mut().unwrap() {
            let owner = &mut runner["_responseHorseData"]["viewer_id"];
            *owner = (owner.as_i64().unwrap() + 100).into();
        }
        let champions = json(&races.join("act_19.json"));
        let trials = json(&races.join("../Team trials/teams_21.json"));

        // All umas have training data here, which comes from the accessor.
        let mut room = career.clone();
        room["<RaceType>k__BackingField"] = "RoomMatch".into();
        let runners = room["<RaceHorse>k__BackingField"].as_array_mut().unwrap();
        let some = runners[0]["<TrainedCharaData>k__BackingField"].clone();
        for runner in runners {
            let trained = &mut runner["<TrainedCharaData>k__BackingField"];
            if trained.is_null() {
                *trained = some.clone();
            }
        }
        std::fs::write(&original, room.to_string()).unwrap();
        let started = Instant::now();
        unity::play(&room, Source::Accessor);
        println!("  {:?} to read a race", started.elapsed());
        game.until("room match", || count("Room match") == 1);
        let file = only("Room match");
        println!("  {}", file.display());
        game.check("room match: same contents", contents(&file) == contents(&original));
        let value = json(&file);
        let text = value.to_string();
        game.check("no ids of players are saved", !text.contains("viewer"));
        game.check("unrelated objects are left out", !text.contains("owner"));
        let pair = &value["raceHorse"][0]["responseHorseData"]["pair"];
        let good = pair["first"] == 0.25 && pair["second"] == 77 && value["distance"] == 2.5;
        game.check("structures and fractions are read", good);
        game.until("announced", || !NOTICES.lock().unwrap().is_empty());

        game.check("exceptions of the game get through", unity::play_failing());

        // Seeing the same race again, once more or in another object.
        unity::play(&room, Source::Accessor);
        unity::play(&room, Source::Race);
        // Champions Meetings hand the training data over later or earlier.
        std::fs::write(&original, champions.to_string()).unwrap();
        unity::play(&champions, Source::Lobby);
        game.until("champions meeting", || count("Champions meeting") == 1);
        // The last uma has no training data at all in this file.
        let file = only("Champions meeting");
        game.until("training data", || contents(&file) == contents(&original));
        game.check("champions meeting: same contents", true);
        game.check("the same race is saved once", count("Room match") == 1);
        std::fs::remove_file(&file).unwrap();
        unity::play(&career, Source::Race);
        unity::play(&champions, Source::Util);
        game.until("champions meeting", || count("Champions meeting") == 1);
        let file = only("Champions meeting");
        game.check("the other way around, too", contents(&file) == contents(&original));
        std::fs::write(&original, career.to_string()).unwrap();
        game.check("career: same contents", contents(&only("Career")) == contents(&original));

        // Nobody knows the training data.
        let mut practice = career.clone();
        practice["<RaceType>k__BackingField"] = "Practice".into();
        unity::play(&practice, Source::Nowhere);
        game.until("practice", || count("Practice room") == 1);
        let text = std::fs::read_to_string(only("Practice room")).unwrap();
        let practice = parse_race_file(&text, "").unwrap();
        game.check("missing training data is noticed", practice[0].missing_training_data);

        // Team Trials show their races one by one after the results came in.
        let path = races.join("../Team trials/teams_21.json");
        unity::play_team_trials(&trials);
        let mut single = career.clone();
        single["<RaceType>k__BackingField"] = "TeamStadium".into();
        unity::play(&single, Source::Race);
        game.until("team trials", || count("Team trials") == 1);
        game.check("team trials: same contents", contents(&only("Team trials")) == contents(&path));
        game.frames(20);
        let folders = std::fs::read_dir(saved).unwrap().count();
        game.check("their races are not saved one by one", folders == 5 && count("Team trials") == 1);
        let left = std::fs::read_dir(saved.join("Room match")).unwrap().flatten();
        let left = left.filter(|f| !f.file_name().to_string_lossy().ends_with(".json")).count();
        game.check("no temporary files are left", left == 0);
        // Until the interface has noticed them all.
        std::thread::sleep(Duration::from_millis(2500));
        game.frames(200);
        NOTICES.lock().unwrap().clear();
    }

    /// Races are still found when nothing can be hooked.
    fn look(game: &mut Game, races: &Path, saved: &Path, output: &Path) {
        let saved = saved.parent().unwrap();
        let files = |folder: &str| -> Vec<PathBuf> {
            let files = std::fs::read_dir(saved.join(folder)).into_iter().flatten().flatten();
            let files = files.map(|f| f.path()).filter(|f| !f.ends_with("older race.json"));
            files.filter(|f| f.extension().is_some_and(|e| e == "json")).collect()
        };
        let plain = game.picture();
        let mut race = json(&races.join("act_19.json"));
        unity::play(&race, Source::Race);
        game.until("a race is found", || files("Champions meeting").len() == 1);
        let original = output.join("original.json");
        std::fs::write(&original, race.to_string()).unwrap();
        let same = contents(&files("Champions meeting")[0]) == contents(&original);
        game.check("look: same contents", same);
        for i in 0..90 {
            unity::set_clock(30.0 + i as f32 / 60.0, 4);
            game.frames(1);
        }
        game.check("look: the overlay follows the race", game.picture() != plain);
        // Without the answer of the server, Team Trials are saved race by race.
        race["<RaceType>k__BackingField"] = "TeamStadium".into();
        unity::play(&race, Source::Race);
        game.until("a race of Team Trials", || files("Team trials").len() == 1);
        game.check("look: Team Trials, too", files("Team trials").len() == 1);
        game.frames(200);
        let count = files("Champions meeting").len() + files("Team trials").len();
        game.check("look: every race is saved once", count == 2);
    }

    /// Shows a race with a running clock and looks at the overlay.
    fn overlay(game: &mut Game, races: &Path, output: &Path, settings: &Path, plain: &[u8]) {
        let asked = || unity::ASKED.load(std::sync::atomic::Ordering::SeqCst);
        let race = json(&races.join("act_18.json"));
        // Lets the clock run at its normal speed for a while.
        let run = |game: &Game, from: f32, seconds: f32, state: i32| {
            let start = Instant::now();
            while start.elapsed().as_secs_f32() < seconds {
                unity::set_clock(from + start.elapsed().as_secs_f32(), state);
                game.frames(1);
            }
        };
        game.key(VK_F9);
        let notices = std::mem::take(&mut *NOTICES.lock().unwrap());
        game.key(VK_F9);
        NOTICES.lock().unwrap().clear();
        game.check("overlay: the key turns it off", notices == ["Race overlay off"]);
        game.check("overlay: nothing is shown without a race", game.picture() == plain);

        unity::play(&race, Source::Race);
        game.frames(60);
        game.check("overlay: not before the race", game.picture() == plain);
        for _ in 0..30 {
            unity::set_clock(0.0, 2);
            game.frames(1);
        }
        game.check("overlay: not at the gates", game.picture() == plain);
        run(game, 20.0, 1.5, 4);
        let shown = game.picture();
        game.check("overlay: it is there during the race", shown != plain);
        run(game, 40.0, 1.0, 4);
        game.save(output.join("7-overlay.png"));
        game.check("overlay: it follows the race", game.picture() != shown);
        game_messages();
        // On the standings, which are at the left.
        game.click(100, 430);
        game.key(VK_A);
        let messages = game_messages();
        let expected = [WM_LBUTTONDOWN, WM_LBUTTONUP, WM_KEYDOWN, WM_CHAR, WM_KEYUP];
        game.check("overlay: mouse and keys still reach the game", messages == expected);
        // A scene for a skill stops the clock.
        std::thread::sleep(Duration::from_millis(2500));
        game.frames(20);
        game.check("overlay: it stays while the clock stands still", game.picture() != plain);
        game.key(VK_F9);
        game.frames(100);
        game.check("overlay: it can be hidden during the race", game.picture() == plain);
        game.key(VK_F9);
        run(game, 45.0, 0.6, 4);
        game.check("overlay: and shown again", game.picture() != plain);
        game.check("overlay: its key is kept from the game", game_messages().is_empty());
        run(game, 80.0, 3.0, 5);
        game.check("overlay: it leaves after the finish", game.picture() == plain);

        // The state of the race is not what the plugin expects.
        unity::play(&race, Source::Race);
        run(game, 30.0, 1.0, 77);
        game.check("overlay: a running clock is enough", game.picture() != plain);
        unity::leave_race();
        std::thread::sleep(Duration::from_millis(3200));
        game.frames(120);
        game.check("overlay: it leaves with the race", game.picture() == plain);
        let before = asked();
        game.frames(30);
        game.check("overlay: the game is left alone afterwards", asked() == before);

        // Moves the standings, which show the race that was opened last.
        game_messages();
        game.key(VK_F8);
        game.click(305, 62);
        game.frames(10);
        game.click(100, 577);
        game.frames(30);
        game.save(output.join("8-arrange.png"));
        game.move_to(100, 430);
        game.post(WM_LBUTTONDOWN, 1, (430 << 16) | 100);
        game.frames(3);
        game.move_to(500, 330);
        game.post(WM_LBUTTONUP, 0, (330 << 16) | 500);
        game.frames(10);
        game.save(output.join("9-arranged.png"));
        let saved = json(settings)["hud"]["wide"]["runners"].clone();
        println!("  standings moved to {saved}");
        let moved = saved[0].as_f64().unwrap_or(0.0) > 0.2 && saved[1].as_f64().unwrap_or(1.0) < 0.45;
        game.check("overlay: panels can be moved", moved);
        game.check("overlay: without the game noticing", game_messages().is_empty());
        // Closes it again, by way of the window.
        game.key(VK_F8);
        game.key(VK_F8);
        game.frames(60);
        game.check("overlay: gone after moving the panels", game.picture() == plain);
        std::thread::sleep(Duration::from_millis(2500));
        game.frames(100);
        NOTICES.lock().unwrap().clear();
    }

    /// Starts the fake Unity.
    fn start_unity(game: &mut Game, races: &Path) {
        unity::on_game_thread();
        unity::prepare(&json(&races.join("act_19.json")));
        game.check("nothing is hooked before the game is ready", unity::hook_count() == 0);
        for ready in READY.lock().unwrap().iter() {
            unsafe { ready(std::ptr::null_mut()) };
        }
        if unity::NO_HOOKS.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(1));
        } else {
            game.until("hooks", || unity::hook_count() == 4);
        }
        game.until("detached", || unity::ATTACHED.load(std::sync::atomic::Ordering::SeqCst) == 0);
        std::thread::sleep(Duration::from_millis(200));
        game.frames(2);
    }

    fn run(races: &Path, saved: &Path, output: &Path, settings: &Path, part: Option<&str>) {
        let wanted = |name: &str| part.is_none_or(|part| part == name);
        let mut game = Game::new([1280, 860]);
        let callbacks = std::mem::take(&mut *PRESENT.lock().unwrap());
        let plain = game.picture();
        PRESENT.lock().unwrap().extend(callbacks);
        game.frames(20);
        let closed = game.picture();
        game.check("closed: the picture is untouched", closed == plain);

        if part == Some("look") {
            unity::NO_HOOKS.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        start_unity(&mut game, races);
        if part == Some("look") {
            look(&mut game, races, saved, output);
        }
        if wanted("record") {
            record(&mut game, races, saved, output);
        }
        if wanted("overlay") {
            overlay(&mut game, races, output, settings, &plain);
        }
        if wanted("window") {
            window(&mut game, races, saved, output, settings, &plain);
        }
        let errors = std::mem::take(&mut *ERRORS.lock().unwrap());
        game.check("no errors in the log", errors.is_empty());
        std::process::exit(i32::from(game.failed));
    }

    fn window(
        game: &mut Game,
        races: &Path,
        saved: &Path,
        output: &Path,
        settings: &Path,
        plain: &[u8],
    ) {

        // A race finishes while the window is closed.
        std::fs::copy(races.join("room_17.json"), saved.join("live.json")).unwrap();
        game.until("notification", || !NOTICES.lock().unwrap().is_empty());
        let notices = std::mem::take(&mut *NOTICES.lock().unwrap());
        println!("  notification: {notices:?}");
        game.check("a new race is announced", notices == ["Race analysis ready - press F8"]);

        game_messages();
        game.key(VK_F8);
        game.frames(20);
        game.save(output.join("1-hidden.png"));
        game.check("the hotkey is kept from the game", game_messages().is_empty());
        game.check("open: the window is drawn", game.picture() != plain);

        game.click(240, 62);
        game.frames(5);
        game.save(output.join("1-hidden-list.png"));
        game.click(47, 62);

        // "Show results" is in the middle of the window.
        game.click(640, 272);
        game.frames(20);
        game.save(output.join("2-results.png"));
        game.check("clicks in the window are kept from the game", game_messages().is_empty());
        game.click(2, 850);
        let messages = game_messages();
        game.check("clicks next to it reach the game", messages == [WM_LBUTTONDOWN, WM_LBUTTONUP]);
        game.key(VK_A);
        let messages = game_messages();
        game.check(&format!("keys reach the game {messages:x?}"), messages == [WM_KEYDOWN, WM_CHAR, WM_KEYUP]);

        // First row, then the wheel over the details.
        game.click(300, 190);
        game.move_to(600, 600);
        for _ in 0..3 {
            game.post(WM_MOUSEWHEEL, (-120i32 << 16) as u32 as usize, ((600 << 16) | 600) as isize);
            game.frames(6);
        }
        game.frames(20);
        game.save(output.join("3-details.png"));
        game.check("the wheel is kept from the game", game_messages().is_empty());

        let resized = game.resize([720, 1000]);
        game.check("the game can resize its picture", resized);
        game.frames(20);
        game.save(output.join("4-resized.png"));
        let resized = game.resize([1280, 860]);
        game.check("and back", resized);
        game.frames(10);

        // Settings: type into the race folder field, with a character that
        // arrives in two parts.
        game.click(305, 62);
        game.save(output.join("5-settings.png"));
        game.click(200, 677);
        for unit in "Test \u{1f434}".encode_utf16() {
            game.post(WM_KEYDOWN, VK_PACKET.0 as usize, 1);
            game.frames(1);
            game.post(WM_CHAR, unit as usize, 1);
            game.frames(1);
        }
        game.frames(5);
        game.save(output.join("6-typing.png"));
        let messages = game_messages();
        game.check(&format!("text is kept from the game {messages:x?}"), messages.is_empty());

        let start = Instant::now();
        for _ in 0..100 {
            game.frame();
            game.show();
        }
        println!("  {:.2} ms per frame while open", start.elapsed().as_secs_f64() * 10.0);

        // The Hachimi menu item closes it as well.
        let item = MENU.lock().unwrap()[0];
        item(std::ptr::null_mut());
        game.frames(5);
        let closed = game.picture();
        game.check("closed again: the picture is untouched", closed == plain);
        let start = Instant::now();
        for _ in 0..100 {
            game.frame();
            game.show();
        }
        println!("  {:.2} ms per frame while closed", start.elapsed().as_secs_f64() * 10.0);

        println!("  settings file exists: {}", settings.exists());
    }
}

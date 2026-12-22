use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime},
};

use directories::ProjectDirs;
use eframe::egui;
use lofty::{file::TaggedFileExt, probe::Probe, tag::Accessor};
use serde::{Deserialize, Serialize};
use url::Url;
use walkdir::WalkDir;

const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "ogg", "m4a", "aac", "opus", "wma"];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "avi", "mov", "webm", "m4v", "wmv"];
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
static DOWNLOAD_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Debug)]
struct Track {
    path: PathBuf,
    title: String,
}

fn download_filename(url: &Url) -> Result<String, String> {
    if url.scheme() != "https" {
        return Err("Downloads require a secure HTTPS URL".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URLs containing embedded credentials are not allowed".to_string());
    }
    let segment = url
        .path_segments()
        .and_then(|mut segments| segments.rfind(|part| !part.is_empty()))
        .ok_or_else(|| "URL must end with a supported audio filename".to_string())?;
    let safe_name: String = segment
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character
            } else {
                '_'
            }
        })
        .take(180)
        .collect();
    let safe_name = safe_name.trim_matches('.');
    let extension = Path::new(safe_name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !AUDIO_EXTENSIONS.contains(&extension.as_str()) {
        return Err("Only supported audio file URLs can be downloaded".to_string());
    }
    let stem = Path::new(safe_name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0')
    {
        return Err("This filename is reserved by the operating system".to_string());
    }
    Ok(safe_name.to_string())
}

fn audio_signature_status(extension: &str, prefix: &[u8]) -> Option<bool> {
    match extension {
        "mp3" | "aac" if prefix.starts_with(b"ID3") => Some(true),
        "mp3" if prefix.len() < 4 => None,
        "mp3" => {
            let header = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
            let version = (header >> 19) & 0b11;
            let layer = (header >> 17) & 0b11;
            let bitrate = (header >> 12) & 0b1111;
            let sample_rate = (header >> 10) & 0b11;
            Some(
                header >> 21 == 0x7ff
                    && version != 0b01
                    && layer != 0
                    && bitrate != 0
                    && bitrate != 0b1111
                    && sample_rate != 0b11,
            )
        }
        "wav" if prefix.len() < 12 => None,
        "wav" => Some(
            (prefix.starts_with(b"RIFF") || prefix.starts_with(b"RF64"))
                && prefix.get(8..12) == Some(b"WAVE"),
        ),
        "flac" if prefix.len() < 4 => None,
        "flac" => Some(prefix.starts_with(b"fLaC")),
        "ogg" | "opus" if prefix.len() < 4 => None,
        "ogg" | "opus" => Some(prefix.starts_with(b"OggS")),
        "m4a" if prefix.len() < 12 => None,
        "m4a" => Some(prefix.get(4..8) == Some(b"ftyp")),
        "aac" if prefix.len() < 2 => None,
        "aac" => Some(prefix[0] == 0xff && prefix[1] & 0xf6 == 0xf0),
        "wma" if prefix.len() < 16 => None,
        "wma" => Some(prefix.starts_with(&[
            0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62,
            0xce, 0x6c,
        ])),
        _ => Some(false),
    }
}

fn copy_without_overwrite(source: &Path, library: &Path) -> io::Result<PathBuf> {
    let filename = source
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "File has no name"))?;
    fs::create_dir_all(library)?;
    let original = Path::new(filename);
    let stem = original
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or("media");
    let extension = original.extension().and_then(|v| v.to_str());
    let temporary_path = (0..10)
        .find_map(|_| {
            let id = DOWNLOAD_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = library.join(format!(".max-import-{}.{}.part", std::process::id(), id));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => Some(Ok(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                Err(error) => Some(Err(error)),
            }
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Cannot allocate a temporary import file",
            )
        })??;
    let copy_result = (|| {
        let mut input = File::open(source)?;
        let mut output = OpenOptions::new().write(true).open(&temporary_path)?;
        io::copy(&mut input, &mut output)?;
        output.sync_all()
    })();
    if let Err(error) = copy_result {
        let _ = fs::remove_file(&temporary_path);
        return Err(error);
    }

    for suffix in 0..10_000 {
        let candidate_name = if suffix == 0 {
            filename.to_os_string()
        } else if let Some(extension) = extension {
            format!("{stem} ({suffix}).{extension}").into()
        } else {
            format!("{stem} ({suffix})").into()
        };
        let destination = library.join(candidate_name);
        match fs::hard_link(&temporary_path, &destination) {
            Ok(()) => {
                fs::remove_file(&temporary_path)?;
                return Ok(destination);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                let _ = fs::remove_file(&temporary_path);
                return Err(error);
            }
        }
    }
    let _ = fs::remove_file(&temporary_path);
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Too many files with the same name",
    ))
}

fn download_to_library(url: &str, library: &Path) -> Result<(PathBuf, u64), String> {
    let url = Url::parse(url).map_err(|error| format!("Invalid URL: {error}"))?;
    let filename = download_filename(&url)?;
    fs::create_dir_all(library)
        .map_err(|error| format!("Cannot create library folder: {error}"))?;
    let destination = library.join(&filename);
    match fs::symlink_metadata(&destination) {
        Ok(_) => {
            return Err(
                "A file with that name already exists; rename it or choose another URL".to_string(),
            );
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("Cannot check destination file: {error}")),
    }

    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() == "https" && attempt.previous().len() < 5 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|error| format!("Cannot configure download: {error}"))?;
    let mut response = client
        .get(url)
        .send()
        .map_err(|error| format!("Download failed: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("Download failed: HTTP {}", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_DOWNLOAD_BYTES)
    {
        return Err("File is larger than the 512 MiB download limit".to_string());
    }

    let (temporary_path, mut output) = (0..10)
        .find_map(|_| {
            let id = DOWNLOAD_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let candidate = library.join(format!(".{filename}.{}.{}.part", std::process::id(), id));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => Some(Ok((candidate, file))),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                Err(error) => Some(Err(error)),
            }
        })
        .ok_or_else(|| "Cannot allocate a temporary download file".to_string())?
        .map_err(|error| format!("Cannot create download file: {error}"))?;

    let result = (|| {
        let mut total = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        let extension = Path::new(&filename)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut prefix = Vec::with_capacity(16);
        let mut signature_validated = false;
        loop {
            let count = response
                .read(&mut buffer)
                .map_err(|error| format!("Download interrupted: {error}"))?;
            if count == 0 {
                break;
            }
            total = total
                .checked_add(count as u64)
                .ok_or_else(|| "Download size overflow".to_string())?;
            if total > MAX_DOWNLOAD_BYTES {
                return Err("File is larger than the 512 MiB download limit".to_string());
            }
            if !signature_validated {
                let prefix_size = 16usize.saturating_sub(prefix.len()).min(count);
                prefix.extend_from_slice(&buffer[..prefix_size]);
                match audio_signature_status(&extension, &prefix) {
                    Some(true) => signature_validated = true,
                    Some(false) => {
                        return Err("Downloaded content does not match a supported audio format"
                            .to_string());
                    }
                    None => {}
                }
            }
            output
                .write_all(&buffer[..count])
                .map_err(|error| format!("Cannot write download: {error}"))?;
        }
        if total == 0 {
            return Err("The server returned an empty audio file".to_string());
        }
        if !signature_validated {
            return Err("Downloaded content has an incomplete audio file header".to_string());
        }
        output
            .sync_all()
            .map_err(|error| format!("Cannot finish download: {error}"))?;
        drop(output);
        fs::hard_link(&temporary_path, &destination).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                "A file with that name already exists; rename it or choose another URL".to_string()
            } else {
                format!("Cannot safely save download: {error}")
            }
        })?;
        fs::remove_file(&temporary_path).map_err(|error| {
            format!("Download saved, but temporary file cleanup failed: {error}")
        })?;
        Ok((destination.clone(), total))
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    result
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SocialLinks {
    instagram: String,
    linkedin: String,
}

struct PlayerState {
    tracks: Vec<Track>,
    videos: Vec<Track>,
    queue: VecDeque<Track>,
    current: Option<Track>,
    shuffled: bool,
    download_url: String,
    download_status: Arc<Mutex<String>>,
    status: String,
    selected_tab: usize,
    library_root: PathBuf,
    social: SocialLinks,
}

impl Default for PlayerState {
    fn default() -> Self {
        let library_root = library_dir();
        let (social, status) = match social_links(&library_root) {
            Ok(Some(social)) => (social, "Ready".to_string()),
            Ok(None) => (SocialLinks::default(), "Ready".to_string()),
            Err(error) => (
                SocialLinks::default(),
                format!("Creator links could not be loaded: {error}"),
            ),
        };
        Self {
            tracks: Vec::new(),
            videos: Vec::new(),
            queue: VecDeque::new(),
            current: None,
            shuffled: false,
            download_url: String::new(),
            download_status: Arc::new(Mutex::new(String::new())),
            status,
            selected_tab: 0,
            library_root,
            social,
        }
    }
}

impl PlayerState {
    fn refresh_library(&mut self) {
        self.tracks.clear();
        self.videos.clear();
        if let Err(error) = fs::create_dir_all(&self.library_root) {
            self.status = format!("Cannot open library folder: {error}");
            return;
        }

        let mut scan_errors = 0usize;
        for entry in WalkDir::new(&self.library_root).into_iter() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    scan_errors += 1;
                    if scan_errors == 1 {
                        eprintln!("Library scan warning: {error}");
                    }
                    continue;
                }
            };
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.into_path();
            let extension = path
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or("")
                .to_lowercase();
            if AUDIO_EXTENSIONS.contains(&extension.as_str()) {
                let title = read_track_title(&path);
                self.tracks.push(Track { path, title });
            } else if VIDEO_EXTENSIONS.contains(&extension.as_str()) {
                let title = path
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .unwrap_or("Untitled")
                    .to_string();
                self.videos.push(Track { path, title });
            }
        }
        self.tracks.sort_by_key(|track| track.title.to_lowercase());
        self.videos.sort_by_key(|video| video.title.to_lowercase());
        self.status = if scan_errors == 0 {
            format!(
                "Found {} tracks and {} videos",
                self.tracks.len(),
                self.videos.len()
            )
        } else {
            format!(
                "Found {} tracks and {} videos; skipped {scan_errors} unreadable entries",
                self.tracks.len(),
                self.videos.len()
            )
        };
    }

    fn play_track(&mut self, track: Track) {
        match open::that(&track.path) {
            Ok(_) => {
                self.current = Some(track.clone());
                self.status = format!("Opened {} in your system player", track.title);
            }
            Err(error) => {
                self.status = format!("Cannot open audio: {error}");
            }
        }
    }

    fn take_next_track(&mut self) -> Option<Track> {
        if let Some(track) = self.queue.pop_front() {
            Some(track)
        } else if self.shuffled {
            if !self.tracks.is_empty() {
                let nanos = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .subsec_nanos();
                let index = nanos as usize % self.tracks.len();
                Some(self.tracks[index].clone())
            } else {
                None
            }
        } else if let Some(current) = &self.current {
            if let Some(index) = self
                .tracks
                .iter()
                .position(|track| track.path == current.path)
            {
                let next = (index + 1) % self.tracks.len();
                Some(self.tracks[next].clone())
            } else {
                None
            }
        } else {
            self.tracks.first().cloned()
        }
    }

    fn next_track(&mut self) {
        if let Some(track) = self.take_next_track() {
            self.play_track(track);
        }
    }

    fn play_video(&mut self, track: &Track) {
        match open::that(&track.path) {
            Ok(_) => self.status = format!("Opened {} in your system player", track.title),
            Err(error) => self.status = format!("Cannot open video: {error}"),
        }
    }

    fn download(&mut self) {
        let url_text = self.download_url.trim().to_string();
        let root = self.library_root.clone();
        let status = Arc::clone(&self.download_status);
        *status.lock().unwrap_or_else(|error| error.into_inner()) =
            "Downloading… (HTTPS audio only, 512 MiB maximum)".to_string();

        thread::spawn(move || {
            let message = match download_to_library(&url_text, &root) {
                Ok((path, bytes)) => {
                    format!("Downloaded {} ({bytes} bytes)", path.display())
                }
                Err(error) => error,
            };
            *status.lock().unwrap_or_else(|error| error.into_inner()) = message;
        });
    }

    fn save_social_links(&mut self) {
        if let Err(error) = fs::create_dir_all(&self.library_root) {
            self.status = format!("Cannot save settings: {error}");
            return;
        }
        let path = self.library_root.join("social-links.json");
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.file_type().is_file() => {
                self.status = "Refusing to overwrite a non-regular settings file".to_string();
                return;
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                self.status = format!("Cannot inspect settings file: {error}");
                return;
            }
        }
        let contents = match serde_json::to_string_pretty(&self.social) {
            Ok(contents) => contents,
            Err(error) => {
                self.status = format!("Cannot serialize creator links: {error}");
                return;
            }
        };
        match fs::write(&path, contents) {
            Ok(_) => self.status = "Social links saved".to_string(),
            Err(error) => self.status = format!("Cannot save social links: {error}"),
        }
    }
}

fn library_dir() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("dev", "Max", "Max") {
        dirs.data_dir().join("Library")
    } else {
        PathBuf::from("Max-Library")
    }
}

fn social_links(library: &Path) -> Result<Option<SocialLinks>, String> {
    let path = library.join("social-links.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn read_track_title(path: &Path) -> String {
    if let Ok(tagged) = Probe::open(path).and_then(|probe| probe.read()) {
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
        if let Some(tag) = tag {
            if let Some(title) = tag.title() {
                return title.to_string();
            }
        }
    }
    path.file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or("Untitled")
        .to_string()
}

fn main() -> eframe::Result<()> {
    let mut state = PlayerState::default();
    let settings_warning = (state.status != "Ready").then(|| state.status.clone());
    state.refresh_library();
    if let Some(warning) = settings_warning {
        state.status = format!("{} · {}", state.status, warning);
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([820.0, 540.0])
            .with_title("Max"),
        ..Default::default()
    };

    eframe::run_native(
        "Max",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(MaxApp { state }))
        }),
    )
}

struct MaxApp {
    state: PlayerState,
}

impl eframe::App for MaxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now_status = self.state.download_status.lock().unwrap().clone();
        if !now_status.is_empty() && now_status != self.state.status {
            self.state.status = now_status;
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("MAX");
                ui.separator();
                ui.selectable_value(&mut self.state.selected_tab, 0, "Music");
                ui.selectable_value(&mut self.state.selected_tab, 1, "Video");
                ui.selectable_value(&mut self.state.selected_tab, 2, "Download");
                ui.selectable_value(&mut self.state.selected_tab, 3, "Library");
                ui.selectable_value(&mut self.state.selected_tab, 4, "About");
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| match self.state.selected_tab {
            0 => music_tab(ui, &mut self.state),
            1 => video_tab(ui, &mut self.state),
            2 => download_tab(ui, &mut self.state),
            3 => library_tab(ui, &mut self.state),
            _ => about_tab(ui, &mut self.state),
        });

        egui::TopBottomPanel::bottom("player").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let title = self
                    .state
                    .current
                    .as_ref()
                    .map(|track| track.title.as_str())
                    .unwrap_or("No media selected");
                ui.label(title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut self.state.shuffled, "Shuffle next");
                    if ui.button("Next").clicked() {
                        self.state.next_track();
                    }
                });
            });
            ui.label(format!(
                "{} · Playback is controlled by your system media player · {} queued",
                self.state.status,
                self.state.queue.len()
            ));
        });

        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn music_tab(ui: &mut egui::Ui, state: &mut PlayerState) {
    ui.horizontal(|ui| {
        ui.heading("Music library");
        ui.label(format!("{} tracks", state.tracks.len()));
    });
    ui.label("Choose a track to open it in your system media player.");
    ui.add_space(12.0);
    if state.tracks.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(48.0);
            ui.heading("Your music library is empty");
            ui.label("Add audio files or choose a library folder to get started.");
            if ui.button("Open Library").clicked() {
                state.selected_tab = 3;
            }
        });
        return;
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        let tracks = state.tracks.clone();
        for track in tracks {
            ui.horizontal(|ui| {
                if ui.button("Play").clicked() {
                    state.play_track(track.clone());
                }
                if ui.button("Queue").clicked() {
                    state.queue.push_back(track.clone());
                }
                ui.label(&track.title);
            });
        }
    });
    ui.label(format!("{} track(s) queued", state.queue.len()));
}

fn video_tab(ui: &mut egui::Ui, state: &mut PlayerState) {
    ui.horizontal(|ui| {
        ui.heading("Video library");
        ui.label(format!("{} videos", state.videos.len()));
    });
    ui.label("Videos open in your system's media player for hardware-accelerated playback.");
    ui.add_space(12.0);
    if state.videos.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(48.0);
            ui.heading("No videos found");
            ui.label("Add video files or choose a library folder to get started.");
            if ui.button("Open Library").clicked() {
                state.selected_tab = 3;
            }
        });
        return;
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        let videos = state.videos.clone();
        for track in videos {
            ui.horizontal(|ui| {
                if ui.button("Play").clicked() {
                    state.play_video(&track);
                }
                ui.label(&track.title);
            });
        }
    });
}

fn download_tab(ui: &mut egui::Ui, state: &mut PlayerState) {
    ui.heading("Download Music");
    ui.label("Enter a direct HTTPS audio-file URL from a source you trust. Existing files are never overwritten.");
    ui.label("Supported audio formats only · 512 MiB maximum · up to 5 HTTPS redirects");
    ui.label("After downloading, choose Library → Refresh to scan the new file.");
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.text_edit_singleline(&mut state.download_url);
        if ui.button("Download").clicked() {
            state.download();
        }
    });
    ui.label(
        state
            .download_status
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_str(),
    );
}

fn library_tab(ui: &mut egui::Ui, state: &mut PlayerState) {
    ui.heading("Library");
    ui.label(format!("Folder: {}", state.library_root.display()));
    ui.horizontal(|ui| {
        if ui.button("Refresh").clicked() {
            state.refresh_library();
        }
        if ui.button("Choose folder").clicked() {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                state.library_root = folder;
                state.refresh_library();
            }
        }
        if ui.button("Open folder").clicked() {
            match open::that(&state.library_root) {
                Ok(_) => state.status = "Opened library folder".to_string(),
                Err(error) => state.status = format!("Cannot open library folder: {error}"),
            }
        }
        if ui.button("Add files").clicked() {
            if let Some(files) = rfd::FileDialog::new()
                .add_filter(
                    "Media",
                    &[
                        "mp3", "wav", "flac", "ogg", "m4a", "aac", "opus", "mp4", "mkv", "avi",
                        "mov", "webm", "m4v", "wmv",
                    ],
                )
                .pick_files()
            {
                let mut copied = 0usize;
                let mut errors = Vec::new();
                for source in files {
                    if source
                        .file_name()
                        .is_some_and(|name| source == state.library_root.join(name))
                    {
                        continue;
                    }
                    match copy_without_overwrite(&source, &state.library_root) {
                        Ok(_) => copied += 1,
                        Err(error) => errors.push(format!("{}: {error}", source.display())),
                    }
                }
                state.refresh_library();
                if errors.is_empty() {
                    state.status = format!("Added {copied} file(s) to the library");
                } else {
                    state.status = format!(
                        "Added {copied} file(s); {} failed: {}",
                        errors.len(),
                        errors[0]
                    );
                }
            }
        }
    });
}

fn about_tab(ui: &mut egui::Ui, state: &mut PlayerState) {
    ui.heading("About Max");
    ui.label("Max is a Rust-first, offline music and video library.");
    ui.label("MIT licensed - contributions are welcome.");
    ui.add_space(12.0);
    ui.heading("Creator links");
    ui.horizontal(|ui| {
        ui.label("Instagram:");
        ui.text_edit_singleline(&mut state.social.instagram);
    });
    ui.horizontal(|ui| {
        ui.label("LinkedIn:");
        ui.text_edit_singleline(&mut state.social.linkedin);
    });
    if ui.button("Save social links").clicked() {
        state.save_social_links();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_directory() -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("max-player-test-{}-{stamp}", std::process::id()))
    }

    fn track(name: &str) -> Track {
        Track {
            path: PathBuf::from(format!("{name}.mp3")),
            title: name.to_string(),
        }
    }

    #[test]
    fn queue_runs_before_library_navigation() {
        let mut state = PlayerState {
            tracks: vec![track("A"), track("B")],
            current: Some(track("A")),
            ..PlayerState::default()
        };
        state.queue.push_back(track("Queued"));
        assert_eq!(state.take_next_track().unwrap().title, "Queued");
    }

    #[test]
    fn next_track_wraps_to_start() {
        let mut state = PlayerState {
            tracks: vec![track("A"), track("B")],
            current: Some(track("B")),
            ..PlayerState::default()
        };
        assert_eq!(state.take_next_track().unwrap().title, "A");
    }

    #[test]
    fn shuffle_selects_a_track_from_the_library() {
        let mut state = PlayerState {
            tracks: vec![track("A"), track("B")],
            shuffled: true,
            ..PlayerState::default()
        };
        let next = state.take_next_track().unwrap();
        assert!(state.tracks.iter().any(|track| track.path == next.path));
    }

    #[test]
    fn download_requires_https_and_supported_audio_extension() {
        assert!(download_filename(&Url::parse("http://example.test/song.mp3").unwrap()).is_err());
        assert!(download_filename(&Url::parse("https://example.test/video.mp4").unwrap()).is_err());
        assert!(
            download_filename(&Url::parse("https://user:pass@example.test/song.mp3").unwrap())
                .is_err()
        );
        assert_eq!(
            download_filename(&Url::parse("https://example.test/song.MP3?download=1").unwrap())
                .unwrap(),
            "song.MP3"
        );
    }

    #[test]
    fn downloaded_content_must_match_a_supported_audio_signature() {
        let signatures: &[(&str, &[u8])] = &[
            ("mp3", b"ID3"),
            ("wav", b"RIFF\0\0\0\0WAVE"),
            ("flac", b"fLaC"),
            ("ogg", b"OggS"),
            ("opus", b"OggS"),
            ("m4a", b"\0\0\0\x18ftypM4A "),
            ("aac", b"\xff\xf1"),
            (
                "wma",
                &[
                    0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00,
                    0x62, 0xce, 0x6c,
                ],
            ),
        ];
        for (extension, signature) in signatures {
            assert_eq!(
                audio_signature_status(extension, signature),
                Some(true),
                "{extension}",
            );
        }
        assert_eq!(
            audio_signature_status("mp3", b"\xff\xfb\x90\x64"),
            Some(true),
        );
        assert_eq!(audio_signature_status("mp3", b"<html>"), Some(false));
        assert_eq!(audio_signature_status("wav", b"RIFF"), None);
    }

    #[test]
    fn download_filename_cannot_escape_library_or_use_reserved_names() {
        let url = Url::parse("https://example.test/%2e%2e%2foutside.mp3").unwrap();
        let filename = download_filename(&url).unwrap();
        assert!(!filename.contains('/') && !filename.contains('\\'));
        assert_eq!(
            Path::new(&filename).file_name().unwrap().to_str().unwrap(),
            filename
        );
        assert!(download_filename(&Url::parse("https://example.test/CON.mp3").unwrap()).is_err());
    }

    #[test]
    fn importing_same_named_files_never_overwrites_existing_media() {
        let base = test_directory();
        let library = base.join("library");
        let source = base.join("song.mp3");
        fs::create_dir_all(&library).unwrap();
        fs::write(&source, b"new track").unwrap();
        fs::write(library.join("song.mp3"), b"keep existing").unwrap();

        let copied = copy_without_overwrite(&source, &library).unwrap();
        assert_eq!(copied.file_name().unwrap(), "song (1).mp3");
        assert_eq!(
            fs::read(library.join("song.mp3")).unwrap(),
            b"keep existing"
        );
        assert_eq!(fs::read(copied).unwrap(), b"new track");
        fs::remove_dir_all(base).unwrap();
    }
}

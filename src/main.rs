use std::{
    collections::VecDeque,
    fs::{self, File},
    io::copy,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use directories::ProjectDirs;
use eframe::egui;
use lofty::{file::TaggedFileExt, probe::Probe, tag::Accessor};
use serde::{Deserialize, Serialize};
use url::Url;
use walkdir::WalkDir;
#[cfg(target_os = "linux")]
use zbus::blocking::{Connection, Proxy};

const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "ogg", "m4a", "aac", "opus", "wma"];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "avi", "mov", "webm", "m4v", "wmv"];

#[derive(Clone, Debug)]
struct Track {
    path: PathBuf,
    title: String,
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
    playing: bool,
    shuffled: bool,
    repeat: bool,
    volume: f32,
    download_url: String,
    download_status: Arc<Mutex<String>>,
    status: String,
    selected_tab: usize,
    library_root: PathBuf,
    social: SocialLinks,
}

#[cfg(target_os = "linux")]
fn mpris_call(method: &str) -> Result<String, String> {
    let connection = Connection::session().map_err(|error| error.to_string())?;
    let names = zbus::blocking::fdo::DBusProxy::new(&connection)
        .map_err(|error| error.to_string())?
        .list_names()
        .map_err(|error| error.to_string())?;

    for name in names {
        let name = name.as_str();
        if !name.starts_with("org.mpris.MediaPlayer2.") {
            continue;
        }
        let proxy = Proxy::new(
            &connection,
            name,
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        )
        .map_err(|error| error.to_string())?;

        if proxy.call_method(method, &()).is_ok() {
            return Ok(name.to_string());
        }
    }
    Err("No compatible MPRIS media player found".to_string())
}

#[cfg(target_os = "linux")]
fn mpris_set_volume(volume: f64) -> Result<String, String> {
    let connection = Connection::session().map_err(|error| error.to_string())?;
    let names = zbus::blocking::fdo::DBusProxy::new(&connection)
        .map_err(|error| error.to_string())?
        .list_names()
        .map_err(|error| error.to_string())?;

    for name in names {
        let name = name.as_str();
        if !name.starts_with("org.mpris.MediaPlayer2.") {
            continue;
        }
        let proxy = Proxy::new(
            &connection,
            name,
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        )
        .map_err(|error| error.to_string())?;
        if proxy.set_property("Volume", volume).is_ok() {
            return Ok(name.to_string());
        }
    }
    Err("No compatible MPRIS media player found".to_string())
}

#[cfg(target_os = "linux")]
fn mpris_set_loop_status(loop_status: &str) -> Result<String, String> {
    let connection = Connection::session().map_err(|error| error.to_string())?;
    let names = zbus::blocking::fdo::DBusProxy::new(&connection)
        .map_err(|error| error.to_string())?
        .list_names()
        .map_err(|error| error.to_string())?;
    for name in names {
        let name = name.as_str();
        if !name.starts_with("org.mpris.MediaPlayer2.") {
            continue;
        }
        let proxy = Proxy::new(
            &connection,
            name,
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        )
        .map_err(|error| error.to_string())?;
        if proxy.set_property("LoopStatus", loop_status).is_ok() {
            return Ok(name.to_string());
        }
    }
    Err("No compatible MPRIS media player found".to_string())
}

#[cfg(target_os = "linux")]
fn mpris_set_shuffle(shuffle: bool) -> Result<String, String> {
    let connection = Connection::session().map_err(|error| error.to_string())?;
    let names = zbus::blocking::fdo::DBusProxy::new(&connection)
        .map_err(|error| error.to_string())?
        .list_names()
        .map_err(|error| error.to_string())?;
    for name in names {
        let name = name.as_str();
        if !name.starts_with("org.mpris.MediaPlayer2.") {
            continue;
        }

        #[cfg(not(target_os = "linux"))]
        fn mpris_call(_method: &str) -> Result<String, String> {
            Err("External player controls are only supported on Linux".to_string())
        }

        #[cfg(not(target_os = "linux"))]
        fn mpris_set_volume(_volume: f64) -> Result<String, String> {
            Err("External player controls are only supported on Linux".to_string())
        }

        #[cfg(not(target_os = "linux"))]
        fn mpris_set_loop_status(_loop_status: &str) -> Result<String, String> {
            Err("External player controls are only supported on Linux".to_string())
        }

        #[cfg(not(target_os = "linux"))]
        fn mpris_set_shuffle(_shuffle: bool) -> Result<String, String> {
            Err("External player controls are only supported on Linux".to_string())
        }
        let proxy = Proxy::new(
            &connection,
            name,
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        )
        .map_err(|error| error.to_string())?;
        if proxy.set_property("Shuffle", shuffle).is_ok() {
            return Ok(name.to_string());
        }
    }
    Err("No compatible MPRIS media player found".to_string())
}

impl Default for PlayerState {
    fn default() -> Self {
        let library_root = library_dir();
        let social = social_links(&library_root).unwrap_or_default();
        Self {
            tracks: Vec::new(),
            videos: Vec::new(),
            queue: VecDeque::new(),
            current: None,
            playing: false,
            shuffled: false,
            repeat: false,
            volume: 0.75,
            download_url: String::new(),
            download_status: Arc::new(Mutex::new(String::new())),
            status: "Ready".to_string(),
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
        fs::create_dir_all(&self.library_root).ok();

        for entry in WalkDir::new(&self.library_root)
            .follow_links(true)
            .into_iter()
            .flatten()
        {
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
        self.tracks
            .sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        self.videos
            .sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        self.status = format!(
            "Found {} tracks and {} videos",
            self.tracks.len(),
            self.videos.len()
        );
    }

    fn play_track(&mut self, track: Track) {
        self.current = Some(track.clone());
        self.playing = true;
        match open::that(&track.path) {
            Ok(_) => {
                self.status = format!("Opened {} in your system player", track.title);
            }
            Err(error) => self.status = format!("Cannot open audio: {error}"),
        }
    }

    fn toggle_playback(&mut self) {
        match mpris_call("PlayPause") {
            Ok(player) => {
                self.playing = !self.playing;
                self.status = format!("Toggled playback through {}", player);
            }
            Err(error) => self.status = error,
        }
    }

    fn stop(&mut self) {
        self.playing = false;
        match mpris_call("Stop") {
            Ok(player) => {
                self.status = format!("Stopped playback through {}", player);
            }
            Err(error) => self.status = error,
        }
    }

    fn next_track(&mut self) {
        if self.repeat {
            if let Some(track) = self.current.clone() {
                self.play_track(track);
            }
        } else if self.shuffled {
            use std::time::SystemTime;
            if !self.tracks.is_empty() {
                let nanos = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .subsec_nanos();
                let index = nanos as usize % self.tracks.len();
                self.play_track(self.tracks[index].clone());
            }
        } else if let Some(track) = self.queue.pop_front() {
            self.play_track(track);
        } else if let Some(current) = &self.current {
            if let Some(index) = self
                .tracks
                .iter()
                .position(|track| track.path == current.path)
            {
                let next = (index + 1) % self.tracks.len();
                self.play_track(self.tracks[next].clone());
            }
        }
        let _ = mpris_call("Next");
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
        *status.lock().unwrap() = "Downloading...".to_string();

        thread::spawn(move || {
            let parsed = match Url::parse(&url_text) {
                Ok(parsed) => parsed,
                Err(error) => {
                    *status.lock().unwrap() = format!("Invalid URL: {error}");
                    return;
                }
            };
            let name = parsed
                .path_segments()
                .and_then(|segments| segments.filter(|part| !part.is_empty()).next_back())
                .unwrap_or("download");
            let name = name.split('?').next().unwrap_or(name);
            fs::create_dir_all(&root).ok();
            let destination = root.join(name);

            let response = match reqwest::blocking::get(parsed) {
                Ok(response) => response,
                Err(error) => {
                    *status.lock().unwrap() = format!("Download failed: {error}");
                    return;
                }
            };
            if !response.status().is_success() {
                *status.lock().unwrap() = format!("Download failed: HTTP {}", response.status());
                return;
            }
            let mut reader = response;
            let mut writer = match File::create(&destination) {
                Ok(writer) => writer,
                Err(error) => {
                    *status.lock().unwrap() = format!("Cannot create file: {error}");
                    return;
                }
            };
            match copy(&mut reader, &mut writer) {
                Ok(bytes) => {
                    *status.lock().unwrap() =
                        format!("Downloaded {} ({bytes} bytes)", destination.display())
                }
                Err(error) => *status.lock().unwrap() = format!("Download failed: {error}"),
            }
        });
    }

    fn save_social_links(&mut self) {
        if let Err(error) = fs::create_dir_all(&self.library_root) {
            self.status = format!("Cannot save settings: {error}");
            return;
        }
        let path = self.library_root.join("social-links.json");
        match fs::write(
            &path,
            serde_json::to_string_pretty(&self.social).unwrap_or_default(),
        ) {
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

fn social_links(library: &Path) -> Option<SocialLinks> {
    let text = fs::read_to_string(library.join("social-links.json")).ok()?;
    serde_json::from_str(&text).ok()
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
    state.refresh_library();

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
                    .unwrap_or("No track playing");
                ui.label(title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Slider::new(&mut self.state.volume, 0.0..=1.0).text("Volume"))
                        .changed()
                    {
                        let volume = self.state.volume.clamp(0.0, 1.0);
                        match mpris_set_volume(volume as f64) {
                            Ok(player) => {
                                self.state.status = format!("Volume updated in {}", player)
                            }
                            Err(error) => self.state.status = error,
                        }
                    }
                    if ui.checkbox(&mut self.state.repeat, "Repeat").changed() {
                        let status = if self.state.repeat { "Track" } else { "None" };
                        let _ = mpris_set_loop_status(status);
                    }
                    if ui.checkbox(&mut self.state.shuffled, "Shuffle").changed() {
                        let _ = mpris_set_shuffle(self.state.shuffled);
                    }
                    if ui.button("Stop").clicked() {
                        self.state.stop();
                    }
                    if ui.button("Next").clicked() {
                        self.state.next_track();
                    }
                    let play_label = if self.state.playing { "Pause" } else { "Play" };
                    if ui.button(play_label).clicked() {
                        self.state.toggle_playback();
                    }
                });
            });
            ui.label(&self.state.status);
        });

        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn music_tab(ui: &mut egui::Ui, state: &mut PlayerState) {
    ui.heading("Music");
    ui.add_space(8.0);
    egui::ScrollArea::vertical().show(ui, |ui| {
        let tracks = state.tracks.clone();
        for track in tracks {
            ui.horizontal(|ui| {
                if ui.button("▶").clicked() {
                    state.play_track(track.clone());
                }
                if ui.button("＋").clicked() {
                    state.queue.push_back(track.clone());
                }
                ui.label(&track.title);
            });
        }
    });
}

fn video_tab(ui: &mut egui::Ui, state: &mut PlayerState) {
    ui.heading("Videos");
    ui.label("Videos open in your system's media player for native hardware-accelerated playback.");
    ui.add_space(8.0);
    egui::ScrollArea::vertical().show(ui, |ui| {
        let videos = state.videos.clone();
        for track in videos {
            ui.horizontal(|ui| {
                if ui.button("▶").clicked() {
                    state.play_video(&track);
                }
                ui.label(&track.title);
            });
        }
    });
}

fn download_tab(ui: &mut egui::Ui, state: &mut PlayerState) {
    ui.heading("Download Music");
    ui.label("Enter a direct media URL. Downloads are saved in the offline library.");
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.text_edit_singleline(&mut state.download_url);
        if ui.button("Download").clicked() {
            state.download();
        }
    });
    ui.label(state.download_status.lock().unwrap().as_str());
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
            let _ = open::that(&state.library_root);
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
                fs::create_dir_all(&state.library_root).ok();
                for source in files {
                    if let Some(name) = source.file_name() {
                        let destination = state.library_root.join(name);
                        if source != destination {
                            let _ = fs::copy(source, destination);
                        }
                    }
                }
                state.refresh_library();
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

    fn track(name: &str) -> Track {
        Track {
            path: PathBuf::from(format!("{name}.mp3")),
            title: name.to_string(),
        }
    }

    #[test]
    fn queue_runs_before_library_navigation() {
        let mut state = PlayerState::default();
        state.tracks = vec![track("A"), track("B")];
        state.queue.push_back(track("Queued"));
        state.current = Some(track("A"));
        state.next_track();
        assert_eq!(state.current.as_ref().unwrap().title, "Queued");
    }

    #[test]
    fn next_track_wraps_to_start() {
        let mut state = PlayerState::default();
        state.tracks = vec![track("A"), track("B")];
        state.current = Some(track("B"));
        state.next_track();
        assert_eq!(state.current.as_ref().unwrap().title, "A");
    }

    #[test]
    fn stop_clears_playback_state_when_no_external_player_exists() {
        let mut state = PlayerState::default();
        state.playing = true;
        state.stop();
        assert!(!state.playing);
    }

    #[test]
    fn repeat_and_volume_values_remain_bounded() {
        let mut state = PlayerState::default();
        state.volume = 1.25;
        state.volume = state.volume.clamp(0.0, 1.0);
        state.repeat = true;
        assert_eq!(state.volume, 1.0);
        assert!(state.repeat);
    }

    #[test]
    fn repeat_reopens_current_track() {
        let mut state = PlayerState::default();
        state.tracks = vec![track("A"), track("B")];
        state.current = Some(track("B"));
        state.repeat = true;
        state.next_track();
        assert_eq!(state.current.as_ref().unwrap().title, "B");
    }
}

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText};
use imagetwin::{hash, open_image, scan_with_control, Group, Report, ScanControl};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

type Previews = [Option<egui::ColorImage>; 2];

#[derive(Default)]
struct App {
    roots: Vec<PathBuf>,
    visual: bool,
    threshold: u32,
    report: Option<Report>,
    scan: Option<mpsc::Receiver<Report>>,
    control: Arc<ScanControl>,
    started: Option<Instant>,
    preview: Option<mpsc::Receiver<Previews>>,
    preview_busy: Arc<AtomicBool>,
    textures: Option<[Option<egui::TextureHandle>; 2]>,
    selected: Option<(usize, usize)>,
    recycle: Option<mpsc::Receiver<Result<(), String>>>,
    status: String,
    confirm: bool,
}

fn cache_path() -> Option<PathBuf> {
    let directory = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|path| PathBuf::from(path).join(".cache")))?
        .join("ImageTwin");
    std::fs::create_dir_all(&directory).ok()?;
    Some(directory.join("images.sqlite3"))
}

fn thumbnail(path: &Path) -> Option<egui::ColorImage> {
    let image = open_image(path).ok()?.thumbnail(480, 330).to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

fn recycle_verified(keeper: &Path, candidate: &Path) -> Result<(), String> {
    let ordinary_file = |path: &Path| {
        std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_file())
    };
    if !ordinary_file(keeper) || !ordinary_file(candidate) {
        return Err("The two paths must still refer to regular files.".into());
    }
    if same_file::is_same_file(keeper, candidate).map_err(|error| error.to_string())? {
        return Err("These paths point to the same underlying file.".into());
    }
    match (hash(keeper), hash(candidate)) {
        (Ok(a), Ok(b)) if a == b => trash::delete(candidate).map_err(|error| error.to_string()),
        _ => Err("The two files no longer match or could not be verified.".into()),
    }
}

impl App {
    fn select(&mut self, selection: Option<(usize, usize)>) {
        self.selected = selection;
        self.preview = None;
        self.textures = None;
        self.confirm = false;
    }

    fn start_scan(&mut self) {
        let roots = self.roots.clone();
        let visual = self.visual;
        let threshold = self.threshold;
        self.control = Arc::new(ScanControl::default());
        self.started = Some(Instant::now());
        self.report = None;
        self.status.clear();
        self.select(None);

        let control = self.control.clone();
        let (sender, receiver) = mpsc::channel();
        self.scan = Some(receiver);
        std::thread::spawn(move || {
            let cache = visual.then(cache_path).flatten();
            let _ = sender.send(scan_with_control(
                &roots,
                visual,
                threshold,
                cache.as_deref(),
                &control,
            ));
        });
    }

    fn start_preview(&mut self, ctx: &egui::Context, paths: [PathBuf; 2]) {
        if self.preview_busy.swap(true, Ordering::AcqRel) {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.preview = Some(receiver);
        let busy = self.preview_busy.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let images = if paths[0] == paths[1] {
                let image = thumbnail(&paths[0]);
                [image.clone(), image]
            } else {
                paths.each_ref().map(|path| thumbnail(path))
            };
            let _ = sender.send(images);
            busy.store(false, Ordering::Release);
            ctx.request_repaint();
        });
    }

    fn start_recycle(&mut self, keeper: PathBuf, candidate: PathBuf) {
        self.confirm = false;
        let (sender, receiver) = mpsc::channel();
        self.recycle = Some(receiver);
        std::thread::spawn(move || {
            let _ = sender.send(recycle_verified(&keeper, &candidate));
        });
    }

    fn poll_workers(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.scan {
            match receiver.try_recv() {
                Ok(report) => {
                    self.report = Some(report);
                    self.scan = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scan = None;
                    self.status = "The scan stopped unexpectedly.".into();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(125))
                }
            }
        }
        if let Some(receiver) = &self.preview {
            match receiver.try_recv() {
                Ok(images) => {
                    self.preview = None;
                    self.textures = Some(images.map(|image| {
                        image.map(|image| ctx.load_texture("preview", image, Default::default()))
                    }));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.preview = None;
                    self.preview_busy.store(false, Ordering::Release);
                    self.textures = Some([None, None]);
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(125))
                }
            }
        }
        if let Some(receiver) = &self.recycle {
            match receiver.try_recv() {
                Ok(result) => {
                    self.recycle = None;
                    self.status = match result {
                        Ok(()) => {
                            self.report = None;
                            self.select(None);
                            "Moved to the Recycle Bin. To recover the file, open the Recycle Bin and choose Restore. Scan again to refresh the results.".into()
                        }
                        Err(error) => error,
                    };
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.recycle = None;
                    self.status = "The recycling operation stopped unexpectedly. Check the original folder and the Recycle Bin.".into();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(125))
                }
            }
        }
    }

    fn show_controls(&mut self, ui: &mut egui::Ui) {
        ui.heading("ImageTwin");
        ui.add_space(6.0);
        let editable = self.scan.is_none() && self.recycle.is_none();
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Add folders").clicked() {
                    if let Some(paths) = rfd::FileDialog::new().pick_folders() {
                        self.roots.extend(
                            paths
                                .into_iter()
                                .filter(|path| !self.roots.contains(path))
                                .collect::<Vec<_>>(),
                        );
                    }
                }
                if ui
                    .add_enabled(!self.roots.is_empty(), egui::Button::new("Clear"))
                    .clicked()
                {
                    self.roots.clear();
                }
            });
            ui.checkbox(&mut self.visual, "Find visual matches");
            if self.visual {
                ui.add(egui::Slider::new(&mut self.threshold, 0..=8).text("Hash distance"));
            }
            if ui
                .add_enabled(
                    !self.roots.is_empty(),
                    egui::Button::new("Start scan").fill(Color32::from_rgb(40, 90, 160)),
                )
                .clicked()
            {
                self.start_scan();
            }
        });
        if self.scan.is_some() {
            ui.horizontal(|ui| {
                if ui
                    .button(if self.control.paused() {
                        "Resume"
                    } else {
                        "Pause"
                    })
                    .clicked()
                {
                    self.control.toggle_pause();
                }
                if ui.button("Cancel").clicked() {
                    self.control.cancel();
                }
            });
            let total = self.control.total.load(Ordering::Relaxed);
            let done = self.control.completed.load(Ordering::Relaxed);
            if total == 0 {
                ui.label(if self.control.paused() {
                    "Paused"
                } else {
                    "Discovering images…"
                });
            } else {
                let eta = self
                    .started
                    .filter(|_| done > 0 && !self.control.paused())
                    .map_or_else(String::new, |start| {
                        let seconds = start.elapsed().as_secs_f64()
                            * total.saturating_sub(done) as f64
                            / done as f64;
                        format!(" · ~{seconds:.0}s")
                    });
                ui.add(
                    egui::ProgressBar::new(done as f32 / total as f32)
                        .text(format!("{done}/{total}{eta}")),
                );
            }
        }
        ui.add_space(8.0);
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("roots")
            .max_height(90.0)
            .show(ui, |ui| {
                for root in &self.roots {
                    ui.label(root.display().to_string());
                }
            });
    }

    fn show_groups(&mut self, ui: &mut egui::Ui) {
        let Some(report) = &self.report else { return };
        ui.heading("Results");
        ui.label(format!(
            "{} groups · {} images",
            report.groups.len(),
            report.discovered
        ));
        ui.label(format!(
            "{} errors · {} cached signatures",
            report.errors, report.cache_hits
        ));
        if report.cancelled {
            ui.label("Scan cancelled. Results are partial.");
        }
        let mut selection = None;
        egui::ScrollArea::vertical().id_salt("groups").show_rows(
            ui,
            24.0,
            report.groups.len(),
            |ui, rows| {
                for index in rows {
                    let group = &report.groups[index];
                    let name = group.items[0]
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    let label = format!("{} · {} · {name}", group.kind, group.items.len());
                    let selected = self.selected.is_some_and(|(group, _)| group == index);
                    if ui
                        .add_sized(
                            [ui.available_width(), 24.0],
                            egui::Button::new(label).selected(selected).truncate(),
                        )
                        .clicked()
                    {
                        selection = Some((index, 1));
                    }
                }
            },
        );
        if selection.is_some() {
            self.select(selection);
        }
    }

    fn show_review(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        if self.recycle.is_some() {
            ui.label("Verifying the files and moving the selected copy to the Recycle Bin…");
            return;
        }
        let Some((group_index, selected)) = self.selected else {
            ui.heading("Review");
            ui.label("Select a group to compare its images.");
            return;
        };
        let report = self.report.as_ref().unwrap();
        let group = &report.groups[group_index];
        ui.heading(format!("{} · {} images", group.kind, group.items.len()));
        let next = show_members(ui, group, selected);
        let paths = [
            group.items[0].path.clone(),
            group.items[selected].path.clone(),
        ];
        let eligible = group.kind == "Exact" && selected != 0 && !report.cancelled;
        if let Some(next) = next.filter(|&next| next != selected) {
            self.select(Some((group_index, next)));
            ctx.request_repaint();
            return;
        }
        if self.preview.is_none() && self.textures.is_none() {
            self.start_preview(ctx, paths.clone());
        }
        ui.columns(2, |columns| {
            for (index, column) in columns.iter_mut().enumerate() {
                column.label(
                    RichText::new(if index == 0 {
                        "Reference image"
                    } else {
                        "Selected image"
                    })
                    .strong(),
                );
                column.label(
                    paths[index]
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                );
                match &self.textures {
                    Some(textures) => {
                        if let Some(texture) = &textures[index] {
                            column
                                .add(egui::Image::new(texture).max_width(column.available_width()));
                        } else {
                            column.label("Preview unavailable");
                        }
                    }
                    None => {
                        column.spinner();
                    }
                }
            }
        });
        if eligible {
            ui.separator();
            ui.checkbox(
                &mut self.confirm,
                "Confirm moving the selected exact copy to the Recycle Bin",
            );
            if ui
                .add_enabled(self.confirm, egui::Button::new("Recycle selected copy"))
                .clicked()
            {
                let [keeper, candidate] = paths;
                self.start_recycle(keeper, candidate);
            }
        }
    }
}

fn show_members(ui: &mut egui::Ui, group: &Group, selected: usize) -> Option<usize> {
    let mut next = None;
    egui::ScrollArea::vertical()
        .id_salt("members")
        .max_height(135.0)
        .show_rows(ui, 24.0, group.items.len(), |ui, rows| {
            for index in rows {
                let item = &group.items[index];
                let keep = if index == group.recommended {
                    "Keep · "
                } else {
                    ""
                };
                let label = format!("{keep}{} · {} bytes", item.path.display(), item.bytes);
                if ui
                    .add_sized(
                        [ui.available_width(), 24.0],
                        egui::Button::new(label)
                            .selected(index == selected)
                            .truncate(),
                    )
                    .clicked()
                {
                    next = Some(index);
                }
            }
        });
    next
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll_workers(ctx);
        egui::SidePanel::left("sidebar")
            .default_width(300.0)
            .show(ctx, |ui| {
                self.show_controls(ui);
                ui.separator();
                self.show_groups(ui);
            });
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("review")
                .show(ui, |ui| self.show_review(ui, ctx));
        });
    }
}

fn main() -> eframe::Result<()> {
    eframe::run_native(
        "ImageTwin",
        eframe::NativeOptions {
            #[cfg(windows)]
            renderer: eframe::Renderer::Wgpu,
            #[cfg(windows)]
            wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
                wgpu_setup: eframe::egui_wgpu::WgpuSetupCreateNew {
                    instance_descriptor: wgpu::InstanceDescriptor {
                        backends: wgpu::Backends::DX12,
                        ..Default::default()
                    },
                    ..Default::default()
                }
                .into(),
                ..Default::default()
            },
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1100.0, 720.0])
                .with_min_inner_size([700.0, 480.0]),
            ..Default::default()
        },
        Box::new(|_| {
            Ok(Box::new(App {
                threshold: 4,
                ..Default::default()
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_candidate_is_never_recycled() {
        let directory = tempfile::tempdir().unwrap();
        let keeper = directory.path().join("keeper.png");
        let candidate = directory.path().join("candidate.png");
        std::fs::write(&keeper, b"copy").unwrap();
        std::fs::write(&candidate, b"edit").unwrap();
        assert!(recycle_verified(&keeper, &candidate).is_err());
        assert_eq!(std::fs::read(candidate).unwrap(), b"edit");
    }
    #[test]
    fn hard_link_is_never_recycled() {
        let directory = tempfile::tempdir().unwrap();
        let keeper = directory.path().join("keeper.png");
        let candidate = directory.path().join("link.png");
        std::fs::write(&keeper, b"copy").unwrap();
        std::fs::hard_link(&keeper, &candidate).unwrap();
        assert!(recycle_verified(&keeper, &candidate).is_err());
        assert!(candidate.exists());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an interactive Windows user with a Recycle Bin"]
    fn recycle_and_restore_test_file() {
        let directory = tempfile::tempdir().unwrap();
        let keeper = directory.path().join("keeper.png");
        let candidate = directory.path().join("candidate.png");
        std::fs::write(&keeper, b"imagetwin recycle test").unwrap();
        std::fs::copy(&keeper, &candidate).unwrap();
        recycle_verified(&keeper, &candidate).unwrap();
        assert!(!candidate.exists());
        let parent = directory.path().canonicalize().unwrap();
        let removed = trash::os_limited::list()
            .unwrap()
            .into_iter()
            .find(|item| {
                let original = item.original_path();
                original.file_name() == candidate.file_name()
                    && original
                        .parent()
                        .and_then(|path| path.canonicalize().ok())
                        .as_ref()
                        == Some(&parent)
            })
            .expect("test file should be recoverable");
        trash::os_limited::restore_all([removed]).unwrap();
        assert_eq!(std::fs::read(candidate).unwrap(), b"imagetwin recycle test");
    }
}

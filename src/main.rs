#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod theme;

use eframe::egui::{self, Color32, RichText};
use imagetwin::{
    open_image, recycle_review_batch, scan_for_review, scan_without_people, Exclusions, Group,
    Item, Removal, Report, ScanControl,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{atomic::Ordering, mpsc, Arc},
    time::Duration,
};

use theme::{
    caption, destructive, panel, primary, title, ACCENT, CANVAS, DANGER, DANGER_TINT, LINE, MUTED,
    SURFACE, TINT,
};
type Preview = (PathBuf, Option<egui::ColorImage>);

fn data_dir() -> Option<PathBuf> {
    let directory = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|path| PathBuf::from(path).join(".cache")))?
        .join("ImageTwin");
    std::fs::create_dir_all(&directory).ok()?;
    Some(directory)
}

fn cache_path() -> Option<PathBuf> {
    Some(data_dir()?.join("images.sqlite3"))
}

fn settings_path() -> Option<PathBuf> {
    Some(data_dir()?.join("scan-options.json"))
}

fn read_settings() -> Exclusions {
    let Some(bytes) = settings_path().and_then(|path| std::fs::read(path).ok()) else {
        return Exclusions::default();
    };
    let mut settings: Exclusions = serde_json::from_slice(&bytes).unwrap_or_default();
    settings.threshold = settings.threshold.clamp(1, 4096);
    settings
}

fn save_settings(settings: Exclusions) -> std::io::Result<()> {
    let path =
        settings_path().ok_or_else(|| std::io::Error::other("Settings folder unavailable"))?;
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec(&settings)?)?;
    std::fs::rename(temporary, path)
}

fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

fn size_label(bytes: u64) -> String {
    for (unit, divisor) in [("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)] {
        if bytes >= divisor {
            return format!("{:.1} {unit}", bytes as f64 / divisor as f64);
        }
    }
    format!("{bytes} B")
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GroupFilter {
    #[default]
    All,
    Exact,
    Visual,
}

impl GroupFilter {
    fn includes(self, exact: bool) -> bool {
        match self {
            Self::All => true,
            Self::Exact => exact,
            Self::Visual => !exact,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GroupSort {
    #[default]
    ScanOrder,
    RecoverableSpace,
    CopyCount,
}

impl GroupSort {
    fn label(self) -> &'static str {
        match self {
            Self::ScanOrder => "Scan order",
            Self::RecoverableSpace => "Most recoverable space",
            Self::CopyCount => "Most copies",
        }
    }
}

fn recoverable_bytes(group: &Group) -> u64 {
    group
        .items
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != group.recommended)
        .map(|(_, item)| item.bytes)
        .sum()
}

fn visible_groups(
    report: &Report,
    filter: GroupFilter,
    search: &str,
    sort: GroupSort,
) -> Vec<usize> {
    let search = search.trim().to_lowercase();
    let mut groups: Vec<_> = report
        .groups
        .iter()
        .enumerate()
        .filter(|(_, group)| {
            filter.includes(group.kind == "Exact")
                && (search.is_empty()
                    || group
                        .items
                        .iter()
                        .any(|item| display_path(&item.path).to_lowercase().contains(&search)))
        })
        .map(|(index, _)| index)
        .collect();
    if sort != GroupSort::ScanOrder {
        groups.sort_by_cached_key(|&index| {
            let group = &report.groups[index];
            let priority = match sort {
                GroupSort::ScanOrder => 0,
                GroupSort::RecoverableSpace => recoverable_bytes(group),
                GroupSort::CopyCount => group.items.len() as u64,
            };
            (std::cmp::Reverse(priority), index)
        });
    }
    groups
}

fn selectable_paths<'a>(
    groups: impl IntoIterator<Item = &'a Group>,
) -> impl Iterator<Item = &'a PathBuf> {
    groups
        .into_iter()
        .flat_map(|group| &group.items)
        .filter(|item| item.snapshot.is_some())
        .map(|item| &item.path)
}

const GROUP_SEARCH_ID: &str = "duplicate-group-search";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ScanMode {
    #[default]
    Duplicates,
    WithoutPeople,
    Damaged,
    #[cfg(windows)]
    Shortcuts,
}

impl ScanMode {
    fn is_shortcuts(self) -> bool {
        #[cfg(windows)]
        {
            self == Self::Shortcuts
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

struct Confirmation {
    items: Vec<Item>,
    survivors: Vec<Vec<Item>>,
    emptied_groups: Vec<String>,
    allow_empty_groups: bool,
    focus_cancel: bool,
}

impl Confirmation {
    fn can_recycle(&self) -> bool {
        !self.items.is_empty() && (self.emptied_groups.is_empty() || self.allow_empty_groups)
    }
}

#[derive(Default)]
struct App {
    roots: Vec<PathBuf>,
    visual: bool,
    hash_distance: u32,
    cancelling: bool,
    exclusions: Exclusions,
    report: Option<Report>,
    scan: Option<mpsc::Receiver<Result<Report, String>>>,
    scan_mode: ScanMode,
    control: Arc<ScanControl>,
    group: Option<usize>,
    group_filter: GroupFilter,
    group_search: String,
    group_sort: GroupSort,
    slider_comparison: bool,
    comparison_split: Option<f32>,
    comparison_slider_id: Option<egui::Id>,
    show_setup: bool,
    comparison: usize,
    reveal_result: Option<usize>,
    reveal_member: Option<usize>,
    checked: HashSet<PathBuf>,
    confirming: Option<Confirmation>,
    recycle: Option<mpsc::Receiver<Removal>>,
    removal: Option<Removal>,
    status: String,
    thumbnails: HashMap<PathBuf, Option<egui::TextureHandle>>,
    texture_order: VecDeque<PathBuf>,
    requests: Vec<PathBuf>,
    previews: Option<mpsc::Receiver<Preview>>,
    mark: Option<egui::TextureHandle>,
}

impl App {
    fn locked(&self) -> bool {
        self.scan.is_some() || self.recycle.is_some() || self.confirming.is_some()
    }

    fn navigate_results(&mut self, ctx: &egui::Context) {
        if self.locked()
            || self.show_setup
            || ctx.memory(|memory| {
                memory.has_focus(egui::Id::new(GROUP_SEARCH_ID))
                    || (self.slider_comparison
                        && self
                            .comparison_slider_id
                            .is_some_and(|id| memory.has_focus(id)))
            })
        {
            return;
        }
        let Some(report) = &self.report else { return };
        if report.groups.is_empty() {
            return;
        }
        let direction = ctx.input_mut(|input| {
            for (key, horizontal, forward) in [
                (egui::Key::ArrowUp, false, false),
                (egui::Key::ArrowDown, false, true),
                (egui::Key::ArrowLeft, true, false),
                (egui::Key::ArrowRight, true, true),
            ] {
                if input.consume_key(egui::Modifiers::NONE, key) {
                    return Some((horizontal, forward));
                }
            }
            None
        });
        let Some((horizontal, forward)) = direction else {
            return;
        };
        let duplicates = self.scan_mode == ScanMode::Duplicates;
        if duplicates && horizontal {
            if let Some(index) = self.group {
                let count = report.groups[index].items.len();
                self.comparison = if forward {
                    (self.comparison + 1).min(count - 1)
                } else {
                    self.comparison.saturating_sub(1)
                };
                self.reveal_member = Some(self.comparison);
            }
            return;
        }
        let visible = if duplicates {
            visible_groups(
                report,
                self.group_filter,
                &self.group_search,
                self.group_sort,
            )
        } else {
            (0..report.groups.len()).collect()
        };
        let row = visible.iter().position(|&index| self.group == Some(index));
        let next = if forward {
            visible.get(row.map_or(0, |row| row + 1))
        } else {
            row.unwrap_or(visible.len())
                .checked_sub(1)
                .and_then(|row| visible.get(row))
        }
        .copied();
        if let Some(index) = next {
            let group = &report.groups[index];
            self.group = Some(index);
            self.comparison = (group.recommended + 1) % group.items.len();
            self.reveal_result = Some(index);
            if duplicates {
                self.reveal_member = Some(self.comparison);
            }
        }
    }

    fn add_roots(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if path.is_dir() {
                if let Ok(path) = path.canonicalize() {
                    if !self.roots.contains(&path) {
                        self.roots.push(path);
                    }
                }
            }
        }
    }

    fn pick_folders(&mut self, frame: &eframe::Frame) {
        let mut dialog = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("Add folders to ImageTwin");
        if let Some(path) = self
            .roots
            .last()
            .cloned()
            .or_else(|| std::env::current_dir().ok())
        {
            dialog = dialog.set_directory(path);
        }
        if let Some(paths) = dialog.pick_folders() {
            self.add_roots(paths);
        }
    }

    fn start_scan(&mut self, mode: ScanMode) {
        self.scan_mode = mode;
        let roots = self.roots.clone();
        let visual = self.visual;
        let hash_distance = self.hash_distance;
        self.cancelling = false;
        let exclusions = self.exclusions;
        self.control = Arc::new(ScanControl::default());
        let control = self.control.clone();
        self.report = None;
        self.group = None;
        self.group_filter = GroupFilter::All;
        self.group_search.clear();
        self.checked.clear();
        self.thumbnails.clear();
        self.texture_order.clear();
        self.previews = None;
        self.removal = None;
        self.status.clear();
        let (tx, rx) = mpsc::channel();
        self.scan = Some(rx);
        std::thread::spawn(move || {
            let report = match mode {
                ScanMode::Damaged => Ok(imagetwin::scan_damaged_images(&roots, &control)),
                ScanMode::WithoutPeople => scan_without_people(&roots, exclusions, &control),
                #[cfg(windows)]
                ScanMode::Shortcuts => imagetwin::scan_image_shortcuts(&roots, &control),
                ScanMode::Duplicates => Ok(scan_for_review(
                    &roots,
                    visual,
                    hash_distance,
                    exclusions,
                    cache_path().as_deref(),
                    &control,
                )),
            };
            let _ = tx.send(report);
        });
    }

    fn poll_workers(&mut self, ctx: &egui::Context) {
        if let Some(scan) = &self.scan {
            match scan.try_recv() {
                Ok(Ok(report)) => {
                    if let Some(first) = report.groups.first() {
                        self.group = Some(0);
                        self.comparison = (first.recommended + 1) % first.items.len();
                    }
                    self.report = Some(report);
                    self.scan = None;
                }
                Ok(Err(error)) => {
                    self.scan = None;
                    self.status = error;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scan = None;
                    self.status = "The scan stopped unexpectedly.".into();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100))
                }
            }
        }
        if let Some(recycle) = &self.recycle {
            match recycle.try_recv() {
                Ok(result) => {
                    if let Some(report) = &mut self.report {
                        let previous = self.group.and_then(|index| {
                            let group = report.groups.get(index)?;
                            let path = group
                                .items
                                .iter()
                                .find(|item| !result.moved.contains(&item.path))?
                                .path
                                .clone();
                            Some((group.kind, path))
                        });
                        report.remove_moved(&result.moved);
                        self.group = previous.and_then(|(kind, path)| {
                            report.groups.iter().position(|group| {
                                group.kind == kind
                                    && group.items.iter().any(|item| item.path == path)
                            })
                        });
                        self.comparison = self.group.map_or(0, |id| {
                            (report.groups[id].recommended + 1) % report.groups[id].items.len()
                        });
                        let visible_files: HashSet<_> = report
                            .groups
                            .iter()
                            .flat_map(|group| group.items.iter().map(|item| &item.path))
                            .collect();
                        self.checked.retain(|path| visible_files.contains(path));
                    }
                    self.recycle = None;
                    self.removal = Some(result);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.recycle = None;
                    self.status = "Removal stopped unexpectedly. Check the original folders and the Recycle Bin.".into();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100))
                }
            }
        }
        if let Some(previews) = &self.previews {
            loop {
                match previews.try_recv() {
                    Ok((path, preview)) => {
                        if self
                            .thumbnails
                            .insert(
                                path.clone(),
                                preview.map(|image| {
                                    ctx.load_texture("image preview", image, Default::default())
                                }),
                            )
                            .is_none()
                        {
                            self.texture_order.push_back(path);
                        }
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.previews = None;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        while self.texture_order.len() > 80 {
            if let Some(path) = self.texture_order.pop_front() {
                self.thumbnails.remove(&path);
            }
        }
    }

    fn load_previews(&mut self, ctx: &egui::Context) {
        if self.previews.is_some() {
            self.requests.clear();
            return;
        }
        let mut seen = HashSet::new();
        let paths: Vec<_> = self
            .requests
            .drain(..)
            .rev()
            .filter(|path| !self.thumbnails.contains_key(path) && seen.insert(path.clone()))
            .take(24)
            .collect();
        if paths.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.previews = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for path in paths {
                let image = open_image(&path).ok().map(|image| {
                    let image = image.thumbnail(560, 370).to_rgba8();
                    egui::ColorImage::from_rgba_unmultiplied(
                        [image.width() as usize, image.height() as usize],
                        image.as_raw(),
                    )
                });
                if tx.send((path, image)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
            drop(tx);
            ctx.request_repaint();
        });
    }

    fn show_scan_options(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.visual, "Include visually similar images");
        if self.visual {
            ui.add(egui::Slider::new(&mut self.hash_distance, 0..=8).text("Hash distance"));
        }
        let mut changed = ui
            .checkbox(&mut self.exclusions.enabled, "Exclude icons and thumbnails")
            .changed();
        ui.add_enabled_ui(self.exclusions.enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label("Skip when both sides are under");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.exclusions.threshold)
                            .range(1..=4096)
                            .suffix(" px"),
                    )
                    .changed();
            });
        });
        if self.exclusions.enabled {
            caption(
                ui,
                "Skips ICO files and thumbnail caches. Small original photos may also be skipped.",
            );
        }
        if changed {
            self.status = save_settings(self.exclusions)
                .err()
                .map_or_else(String::new, |error| {
                    format!("Could not save scan options: {error}")
                });
        }
    }

    fn show_folders(&mut self, ui: &mut egui::Ui) {
        if self.roots.is_empty() {
            return;
        }
        ui.label(RichText::new("Folders").strong());
        let mut remove = None;
        for (index, root) in self.roots.iter().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Remove").clicked() {
                        remove = Some(index);
                    }
                    let path = display_path(root);
                    ui.add(egui::Label::new(&path).truncate())
                        .on_hover_text(path);
                });
            });
        }
        if let Some(index) = remove {
            self.roots.remove(index);
        }
    }

    fn show_startup(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, dropping: bool) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 720.0).max(0.0) / 2.0);
                ui.vertical(|ui| {
                    ui.set_max_width(720.0);
                    ui.add_space(22.0);
                    title(ui, "Choose folders to find duplicate images");
                    caption(ui, "Scan the folders you choose, then compare matches before recycling copies.");
                    ui.add_space(9.0);
                    panel(TINT, 18).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            if let Some(mark) = &self.mark {
                                ui.image((mark.id(), egui::vec2(42.0, 42.0)));
                            }
                            ui.vertical(|ui| {
                                ui.label(RichText::new(if dropping { "Drop to add folders" } else { "Add folders to scan" }).strong().size(17.0));
                                caption(ui, "Drag folders here or choose them with the folder picker.");
                            });
                        });
                        ui.add_space(5.0);
                        if ui.add(if self.roots.is_empty() { primary("Add folders") } else { egui::Button::new("Add folders") }).clicked() {
                            self.pick_folders(frame);
                        }
                    });
                    if !self.roots.is_empty() {
                        panel(SURFACE, 14).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            self.show_folders(ui);
                        });
                    }
                    panel(SURFACE, 14).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(RichText::new("Scan options").strong().size(16.0));
                        self.show_scan_options(ui);
                    });
                    ui.horizontal_wrapped(|ui| {
                        let available = self.roots.iter().any(|root| root.is_dir());
                        let start = ui.add_enabled(available, primary("Start scan"));
                        if !available {
                            caption(ui, "Add a valid folder to start scanning.");
                        }
                        if start.clicked() { self.start_scan(ScanMode::Duplicates); }
                        if ui.add_enabled(available, egui::Button::new("Find images without people"))
                            .on_hover_text("Check photos locally and list candidates for review.").clicked()
                        {
                            self.start_scan(ScanMode::WithoutPeople);
                        }
                        self.show_damaged_command(ui, available);
                        #[cfg(windows)]
                        self.show_shortcut_command(ui, available);
                    });
                });
            });
        });
    }

    fn show_progress(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 720.0).max(0.0) / 2.0);
                ui.vertical(|ui| {
                    ui.set_max_width(720.0);
                    ui.add_space(26.0);
                    title(
                        ui,
                        if self.scan_mode == ScanMode::WithoutPeople {
                            if std::env::var_os("IMAGETWIN_YOLO26_MODEL").is_some() {
                                "Finding images without people · YOLO26n"
                            } else {
                                "Finding images without people · YOLOX-Tiny"
                            }
                        } else if self.scan_mode == ScanMode::Damaged {
                            "Checking for damaged images"
                        } else if self.scan_mode.is_shortcuts() {
                            "Finding image shortcuts"
                        } else {
                            "Scanning images"
                        },
                    );
                    caption(
                        ui,
                        format!(
                            "{} selected folder{}",
                            self.roots.len(),
                            if self.roots.len() == 1 { "" } else { "s" }
                        ),
                    );
                    ui.add_space(12.0);
                    panel(SURFACE, 20).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let paused = self.control.paused();
                        let phase = self.control.phase();
                        let total = self.control.total.load(Ordering::Relaxed);
                        let done = self.control.completed.load(Ordering::Relaxed);
                        ui.horizontal(|ui| {
                            if !paused {
                                ui.add(egui::Spinner::new().size(22.0).color(ACCENT));
                            }
                            ui.label(
                                RichText::new(if self.cancelling {
                                    "Cancelling scan…"
                                } else if paused {
                                    "Scan paused"
                                } else {
                                    phase
                                })
                                .strong()
                                .size(17.0),
                            );
                        });
                        let scanned = self.control.scanned.load(Ordering::Relaxed);
                        let skipped = self.control.skipped.load(Ordering::Relaxed);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(scanned.to_string()).size(24.0).strong());
                            caption(
                                ui,
                                if self.scan_mode == ScanMode::Duplicates {
                                    "discovered"
                                } else {
                                    "scanned"
                                },
                            );
                            ui.add_space(12.0);
                            ui.label(RichText::new(skipped.to_string()).size(24.0).strong());
                            caption(ui, "skipped");
                            let found = self.control.found.load(Ordering::Relaxed);
                            ui.add_space(12.0);
                            ui.label(RichText::new(found.to_string()).size(24.0).strong());
                            caption(
                                ui,
                                if self.scan_mode == ScanMode::Duplicates {
                                    "groups found"
                                } else {
                                    "found"
                                },
                            );
                        });
                        if phase == "Preparing comparison" {
                            let total = self.control.review_total.load(Ordering::Relaxed);
                            let done = self.control.review_completed.load(Ordering::Relaxed);
                            if total > 0 {
                                ui.add(
                                    egui::ProgressBar::new(
                                        (done as f32 / total as f32).clamp(0.0, 1.0),
                                    )
                                    .fill(ACCENT)
                                    .desired_height(10.0),
                                );
                                caption(ui, format!("{done} of {total} files prepared for review"));
                            }
                        } else if total > 0 {
                            let fraction = (done as f32 / total as f32).clamp(0.0, 1.0);
                            ui.add(
                                egui::ProgressBar::new(fraction)
                                    .fill(ACCENT)
                                    .desired_height(10.0),
                            );
                            caption(ui, format!("{:.0}% of scheduled work", fraction * 100.0));
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !self.cancelling,
                                    egui::Button::new(if paused { "Resume" } else { "Pause" }),
                                )
                                .clicked()
                            {
                                self.control.toggle_pause();
                            }
                            if ui
                                .add_enabled(!self.cancelling, egui::Button::new("Cancel scan"))
                                .clicked()
                            {
                                self.cancelling = true;
                                self.control.cancel();
                            }
                        });
                    });
                });
            });
        });
    }

    #[cfg(windows)]
    fn show_shortcut_command(&mut self, ui: &mut egui::Ui, available: bool) {
        if ui
            .add_enabled(available, egui::Button::new("Find image shortcuts"))
            .on_hover_text("Check Windows .lnk files, including links to missing images.")
            .on_disabled_hover_text("Add a valid folder to start scanning.")
            .clicked()
        {
            self.start_scan(ScanMode::Shortcuts);
        }
    }

    fn show_damaged_command(&mut self, ui: &mut egui::Ui, available: bool) {
        if ui
            .add_enabled(available, egui::Button::new("Find damaged images"))
            .on_hover_text("Check supported image files for decoding errors.")
            .clicked()
        {
            self.start_scan(ScanMode::Damaged);
        }
    }

    fn show_file_results(&mut self, ui: &mut egui::Ui) {
        let Some(report) = &self.report else { return };
        let shortcuts = self.scan_mode.is_shortcuts();
        let heading = if shortcuts {
            "Image shortcuts"
        } else {
            "Possibly damaged images"
        };
        ui.label(RichText::new(heading).size(21.0).strong());
        caption(
            ui,
            format!(
                "{} found · {} checked · {} skipped",
                report.groups.len(),
                report.discovered,
                report.skipped
            ),
        );
        if report.errors > 0 {
            ui.colored_label(
                DANGER,
                format!("{} files or folders could not be checked", report.errors),
            );
        }
        if report.cancelled {
            caption(ui, "Scan cancelled. These results are partial.");
        }
        ui.separator();
        let locked = self.locked();
        egui::ScrollArea::vertical()
            .id_salt("single-file-results")
            .show_rows(ui, 50.0, report.groups.len(), |ui, rows| {
                reveal_row(ui, &rows, self.reveal_result.take(), 50.0);
                for index in rows {
                    let item = &report.groups[index].items[0];
                    let status = if shortcuts {
                        report.shortcuts[&item.path].status.label()
                    } else {
                        "Decoding failed"
                    };
                    let name = item.path.file_name().unwrap_or_default().to_string_lossy();
                    ui.push_id(&item.path, |ui| {
                        ui.horizontal(|ui| {
                            let mut checked = self.checked.contains(&item.path);
                            let enabled = !locked && item.snapshot.is_some();
                            let checkbox =
                                ui.add_enabled(enabled, egui::Checkbox::without_text(&mut checked));
                            checkbox.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Checkbox,
                                    enabled,
                                    checked,
                                    format!("Select {name} for removal"),
                                )
                            });
                            if checkbox
                                .on_hover_text("Select file for removal")
                                .on_disabled_hover_text(
                                    "This file must be verified before recycling.",
                                )
                                .changed()
                            {
                                if checked {
                                    self.checked.insert(item.path.clone());
                                } else {
                                    self.checked.remove(&item.path);
                                }
                            }
                            ui.vertical(|ui| {
                                if ui
                                    .add(
                                        egui::Button::new(name)
                                            .truncate()
                                            .selected(self.group == Some(index)),
                                    )
                                    .on_hover_text(display_path(&item.path))
                                    .clicked()
                                {
                                    self.group = Some(index);
                                }
                                caption(ui, status);
                            });
                        });
                    });
                }
            });
    }

    fn show_damaged_details(&self, ui: &mut egui::Ui) {
        let Some(report) = &self.report else { return };
        if let Some(group) = self.group.and_then(|index| report.groups.get(index)) {
            let item = &group.items[0];
            title(ui, "Possible image damage");
            ui.label(display_path(&item.path));
            ui.label(&report.damaged[&item.path]);
            if ui.button("Copy file path").clicked() {
                ui.ctx().copy_text(display_path(&item.path));
            }
        } else {
            title(
                ui,
                if report.groups.is_empty() {
                    if report.cancelled {
                        "Scan cancelled"
                    } else {
                        "No damaged images detected"
                    }
                } else {
                    "Select an image to review"
                },
            );
        }
        caption(ui, "ImageTwin checks the default decoded image. Unsupported formats, access problems, and files exceeding decoder limits are excluded from recycling.");
    }

    #[cfg(windows)]
    fn show_shortcut_details(&self, ui: &mut egui::Ui) {
        let Some(report) = &self.report else { return };
        let Some(group) = self.group.and_then(|index| report.groups.get(index)) else {
            title(
                ui,
                if report.groups.is_empty() {
                    if report.cancelled {
                        "Scan cancelled"
                    } else if report.errors > 0 {
                        "No verified image shortcuts found"
                    } else {
                        "No image shortcuts found"
                    }
                } else {
                    "Select a shortcut to review"
                },
            );
            caption(
                ui,
                "ImageTwin lists Windows .lnk files that point to supported image types.",
            );
            return;
        };
        let item = &group.items[0];
        let target = &report.shortcuts[&item.path];
        title(ui, "Image shortcut");
        ui.label(RichText::new(target.status.label()).strong());
        panel(SURFACE, 12).show(ui, |ui| {
            for (label, path, copy) in [
                ("Shortcut file", &item.path, "Copy shortcut path"),
                ("Image target", &target.path, "Copy target path"),
            ] {
                ui.label(RichText::new(label).strong());
                let path = display_path(path);
                ui.add(egui::Label::new(&path).truncate())
                    .on_hover_text(&path);
                if ui.button(copy).clicked() {
                    ui.ctx().copy_text(path);
                }
            }
        });
        caption(
            ui,
            "Recycling a selected shortcut leaves its target image in place.",
        );
    }

    fn show_groups(&mut self, ui: &mut egui::Ui) {
        if self.scan_mode.is_shortcuts() || self.scan_mode == ScanMode::Damaged {
            self.show_file_results(ui);
            return;
        }
        if self.scan_mode == ScanMode::WithoutPeople {
            self.show_people_results(ui);
            return;
        }
        let Some(report) = &self.report else { return };
        ui.label(RichText::new("Duplicate groups").size(21.0).strong());
        caption(
            ui,
            format!(
                "{} groups  ·  {} scanned  ·  {} skipped",
                report.groups.len(),
                report.discovered,
                report.skipped
            ),
        );
        if report.errors > 0 {
            ui.label(
                RichText::new(format!(
                    "{} files or folders could not be read",
                    report.errors
                ))
                .color(DANGER),
            );
        }
        if report.cancelled {
            caption(ui, "Scan cancelled. Verified copies can still be recycled.");
        }
        if report.groups.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (filter, label) in [
                (GroupFilter::All, "All matches"),
                (GroupFilter::Exact, "Exact"),
                (GroupFilter::Visual, "Visual"),
            ] {
                if ui
                    .add(egui::Button::new(label).selected(filter == self.group_filter))
                    .clicked()
                {
                    self.group_filter = filter;
                    if self
                        .group
                        .is_some_and(|index| !filter.includes(report.groups[index].kind == "Exact"))
                    {
                        self.group = None;
                    }
                }
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.group_search)
                .id(egui::Id::new(GROUP_SEARCH_ID))
                .hint_text("Search file names or folders")
                .desired_width(ui.available_width()),
        );
        egui::ComboBox::from_id_salt("duplicate group sort")
            .selected_text(self.group_sort.label())
            .show_ui(ui, |ui| {
                for sort in [
                    GroupSort::ScanOrder,
                    GroupSort::RecoverableSpace,
                    GroupSort::CopyCount,
                ] {
                    ui.selectable_value(&mut self.group_sort, sort, sort.label());
                }
            });
        let visible = visible_groups(
            report,
            self.group_filter,
            &self.group_search,
            self.group_sort,
        );
        if self.group.is_some_and(|index| !visible.contains(&index)) {
            self.group = None;
        }
        if visible.is_empty() {
            caption(ui, "No groups match this filter.");
            return;
        }
        ui.separator();
        ui.label(
            RichText::new("Image / match type")
                .color(MUTED)
                .small()
                .strong(),
        );
        egui::ScrollArea::vertical().id_salt("groups").show_rows(ui, 65.0, visible.len(), |ui, rows| {
            let row = self.reveal_result.take().and_then(|index| visible.iter().position(|&candidate| candidate == index));
            reveal_row(ui, &rows, row, 65.0);
            for row in rows {
                let index = visible[row];
                let group = &report.groups[index];
                let representative = &group.items[group.recommended];
                let savings = recoverable_bytes(group);
                let exact = group.kind == "Exact";
                let kind = if exact { "Exact duplicates" } else { "Visual matches" };
                let name = representative.path.file_name().unwrap_or_default().to_string_lossy();
                ui.push_id(index, |ui| {
                    egui::Frame::new().fill(if row % 2 == 0 { theme::STRIPE } else { SURFACE })
                        .corner_radius(egui::CornerRadius::same(6)).inner_margin(egui::Margin::same(3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                draw_thumbnail(ui, representative, &self.thumbnails, &mut self.requests, egui::vec2(46.0, 46.0));
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(egui::Label::new(RichText::new(name.as_ref()).strong()).truncate())
                                        .on_hover_text(display_path(&representative.path));
                                    let label = format!("{kind} · {} copies", group.items.len());
                                    if ui.add_sized([ui.available_width(), 27.0], egui::Button::new(label)
                                        .truncate().selected(self.group == Some(index)))
                                        .on_hover_text(format!("{kind} · {} copies\n~{} recoverable if one copy is kept", group.items.len(), size_label(savings)))
                                        .clicked()
                                    {
                                        self.group = Some(index);
                                        self.comparison = (group.recommended + 1) % group.items.len();
                                    }
                                    ui.label(RichText::new(format!("~{} recoverable", size_label(savings))).color(MUTED).small());
                                });
                            });
                        });
                });
            }
        });
    }

    fn show_people_results(&mut self, ui: &mut egui::Ui) {
        let Some(report) = &self.report else { return };
        ui.label(RichText::new("No person detected").size(21.0).strong());
        caption(
            ui,
            format!(
                "{} candidates · {} checked · {} skipped",
                report.groups.len(),
                report.discovered,
                report.skipped
            ),
        );
        if report.errors > 0 {
            ui.label(
                RichText::new(format!(
                    "{} images or folders could not be checked",
                    report.errors
                ))
                .color(DANGER),
            );
        }
        if report.cancelled {
            caption(ui, "Scan cancelled. These results are partial.");
        }
        ui.separator();
        let locked = self.locked();
        egui::ScrollArea::vertical()
            .id_salt("people-results")
            .show_rows(ui, 49.0, report.groups.len(), |ui, rows| {
                reveal_row(ui, &rows, self.reveal_result.take(), 49.0);
                for index in rows {
                    let item = &report.groups[index].items[0];
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            draw_thumbnail(
                                ui,
                                item,
                                &self.thumbnails,
                                &mut self.requests,
                                egui::vec2(45.0, 45.0),
                            );
                            let name = item.path.file_name().unwrap_or_default().to_string_lossy();
                            let mut checked = self.checked.contains(&item.path);
                            let enabled = !locked && item.snapshot.is_some();
                            let checkbox =
                                ui.add_enabled(enabled, egui::Checkbox::without_text(&mut checked));
                            checkbox.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Checkbox,
                                    enabled,
                                    checked,
                                    format!("Select {name} for removal"),
                                )
                            });
                            if checkbox
                                .on_disabled_hover_text("Rescan to verify this image.")
                                .changed()
                            {
                                if checked {
                                    self.checked.insert(item.path.clone());
                                } else {
                                    self.checked.remove(&item.path);
                                }
                            }
                            if ui
                                .add(
                                    egui::Button::new(name)
                                        .truncate()
                                        .selected(self.group == Some(index)),
                                )
                                .on_hover_text(display_path(&item.path))
                                .clicked()
                            {
                                self.group = Some(index);
                            }
                        });
                    });
                }
            });
    }

    fn show_people_preview(&mut self, ui: &mut egui::Ui) {
        let Some(report) = &self.report else { return };
        let Some(index) = self.group else {
            title(
                ui,
                if report.cancelled {
                    "Scan cancelled"
                } else {
                    "No candidate images found"
                },
            );
            caption(ui, "Try another folder. Unsupported and unreadable images are excluded from the results.");
            return;
        };
        let item = &report.groups[index].items[0];
        title(ui, "No person detected");
        caption(
            ui,
            "The detector can miss small, distant or partly hidden people. Review each candidate.",
        );
        panel(SURFACE, 12).show(ui, |ui| {
            let viewport = egui::vec2(
                ui.available_width(),
                (ui.clip_rect().height() - 175.0).clamp(160.0, 480.0),
            );
            draw_thumbnail(ui, item, &self.thumbnails, &mut self.requests, viewport);
            let path = display_path(&item.path);
            ui.add(egui::Label::new(&path).truncate())
                .on_hover_text(&path);
            if ui.button("Copy full path").clicked() {
                ui.ctx().copy_text(path);
            }
        });
    }

    fn show_commands(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.report.is_none() {
            return;
        }
        egui::TopBottomPanel::top("workspace-commands")
            .frame(
                egui::Frame::new()
                    .fill(SURFACE)
                    .inner_margin(egui::Margin::symmetric(16, 7)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!self.locked(), |ui| {
                        if ui.button("Add folders").clicked() {
                            self.pick_folders(frame);
                        }
                        if ui
                            .add(egui::Button::new("Folders & options").selected(self.show_setup))
                            .clicked()
                        {
                            self.show_setup = !self.show_setup;
                        }
                        let valid = self.roots.iter().any(|root| root.is_dir());
                        if ui
                            .add_enabled(valid, primary("Start scan"))
                            .on_disabled_hover_text("Add a valid folder to start scanning.")
                            .clicked()
                        {
                            self.start_scan(ScanMode::Duplicates);
                        }
                        if ui
                            .add_enabled(valid, egui::Button::new("Find images without people"))
                            .on_hover_text("Check photos locally and list candidates for review.")
                            .clicked()
                        {
                            self.start_scan(ScanMode::WithoutPeople);
                        }
                        self.show_damaged_command(ui, valid);
                        #[cfg(windows)]
                        self.show_shortcut_command(ui, valid);
                    });
                    caption(
                        ui,
                        format!(
                            "{} selected folder{}",
                            self.roots.len(),
                            if self.roots.len() == 1 { "" } else { "s" }
                        ),
                    );
                });
            });
    }

    fn show_review(&mut self, ui: &mut egui::Ui) {
        if self.scan_mode == ScanMode::Damaged {
            self.show_damaged_details(ui);
            return;
        }
        #[cfg(windows)]
        if self.scan_mode.is_shortcuts() {
            self.show_shortcut_details(ui);
            return;
        }
        if self.scan_mode == ScanMode::WithoutPeople {
            self.show_people_preview(ui);
            return;
        }
        if self.recycle.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Moving selected copies to the Recycle Bin…");
            });
        }
        let Some(report) = &self.report else { return };
        if report.groups.is_empty() {
            title(
                ui,
                if report.cancelled {
                    "Scan cancelled"
                } else if report.discovered == 0 && report.errors > 0 {
                    "Could not scan these folders"
                } else {
                    "No duplicates found"
                },
            );
            caption(
                ui,
                if report.cancelled {
                    "Start another scan to finish checking the selected folders."
                } else if report.errors > 0 {
                    "Check folder access and try scanning again."
                } else if report.skipped > 0 {
                    "Try adjusting the scan options or adding another folder."
                } else {
                    "Add another folder or include visually similar images in a new scan."
                },
            );
            return;
        }
        let Some(index) = self.group else {
            title(ui, "Select a group to compare");
            caption(
                ui,
                "Choose a group on the left to see its images and select copies to recycle.",
            );
            return;
        };
        let group = &report.groups[index];
        title(
            ui,
            if group.kind == "Exact" {
                "Exact duplicates"
            } else {
                "Visual matches"
            },
        );
        let disabled = self.locked();
        let verified = group
            .items
            .iter()
            .filter(|item| item.snapshot.is_some())
            .count();
        if verified < group.items.len() {
            ui.label(
                "Some copies were not verified. Finish a scan to make those copies selectable.",
            );
        }
        if self.checked.len() >= group.items.len()
            && group
                .items
                .iter()
                .all(|item| self.checked.contains(&item.path))
        {
            ui.label(
                RichText::new("All copies in this group are selected")
                    .color(DANGER)
                    .strong(),
            );
        }
        ui.add_space(8.0);
        let preview_height = (ui.clip_rect().height() - 370.0).clamp(125.0, 330.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.slider_comparison, false, "Side by side");
            ui.selectable_value(&mut self.slider_comparison, true, "Reveal slider");
        });
        if self.slider_comparison {
            let split = self.comparison_split.get_or_insert(0.5);
            let slider = ui.add(
                egui::Slider::new(split, 0.0..=1.0)
                    .show_value(false)
                    .text("Reveal recommended copy"),
            );
            self.comparison_slider_id = Some(slider.id);
            let items = [
                &group.items[group.recommended],
                &group.items[self.comparison],
            ];
            let (rect, preview) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), preview_height),
                egui::Sense::click_and_drag(),
            );
            let preview = preview.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if let Some(pointer) = preview
                .interact_pointer_pos()
                .filter(|_| rect.width() > 0.0)
            {
                *split = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            }
            let divider = rect.left() + rect.width() * *split;
            for (side, item) in items.into_iter().enumerate() {
                let mut clip = rect;
                if side == 0 {
                    clip.max.x = divider;
                } else {
                    clip.min.x = divider;
                }
                paint_thumbnail(
                    &ui.painter().with_clip_rect(clip),
                    rect,
                    item,
                    &self.thumbnails,
                    &mut self.requests,
                    ui.visuals(),
                );
            }
            ui.painter()
                .vline(divider, rect.y_range(), egui::Stroke::new(2.0_f32, ACCENT));
        }
        ui.columns(2, |columns| {
            for (side, (column, id)) in columns
                .iter_mut()
                .zip([group.recommended, self.comparison])
                .enumerate()
            {
                panel(SURFACE, 10).show(column, |column| {
                    let item = &group.items[id];
                    column.label(
                        RichText::new(if side == 0 {
                            "Recommended keep"
                        } else {
                            "Comparison"
                        })
                        .strong(),
                    );
                    let path = display_path(&item.path);
                    column
                        .add(egui::Label::new(&path).truncate())
                        .on_hover_text(&path);
                    if column.button("Copy full path").clicked() {
                        column.ctx().copy_text(path);
                    }
                    if !self.slider_comparison {
                        let width = column.available_width();
                        draw_thumbnail(
                            column,
                            item,
                            &self.thumbnails,
                            &mut self.requests,
                            egui::vec2(width, (width * 0.82).clamp(90.0, preview_height)),
                        );
                    }
                    let dimensions = item.dimensions.map_or_else(
                        || "Dimensions unavailable".into(),
                        |(w, h)| format!("{w} × {h} px"),
                    );
                    caption(
                        column,
                        format!("{dimensions}  /  {}", size_label(item.bytes)),
                    );
                    if let Some((_, reason)) = self.removal.as_ref().and_then(|result| {
                        result.failed.iter().find(|(path, _)| path == &item.path)
                    }) {
                        column.label(RichText::new(reason).color(DANGER));
                    }
                });
            }
        });
        ui.add_space(4.0);
        ui.label(RichText::new("Copies in this group").size(16.0).strong());
        ui.add_enabled_ui(!disabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = if verified == group.items.len() {
                    "Select all in group"
                } else {
                    "Select verified copies"
                };
                if ui
                    .add_enabled(verified > 0, egui::Button::new(label))
                    .clicked()
                {
                    self.checked.extend(
                        group
                            .items
                            .iter()
                            .filter(|item| item.snapshot.is_some())
                            .map(|item| item.path.clone()),
                    );
                }
                if ui.button("Clear group selection").clicked() {
                    for item in &group.items {
                        self.checked.remove(&item.path);
                    }
                }
            });
        });
        egui::ScrollArea::vertical()
            .id_salt("members")
            .max_height(142.0)
            .show_rows(ui, 30.0, group.items.len(), |ui, rows| {
                reveal_row(ui, &rows, self.reveal_member.take(), 30.0);
                for id in rows {
                    let item = &group.items[id];
                    ui.push_id(id, |ui| {
                        ui.horizontal(|ui| {
                            let mut selected = self.checked.contains(&item.path);
                            let eligible = !disabled && item.snapshot.is_some();
                            let name = item.path.file_name().unwrap_or_default().to_string_lossy();
                            let checkbox = ui
                                .add_enabled(eligible, egui::Checkbox::without_text(&mut selected));
                            checkbox.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Checkbox,
                                    eligible,
                                    selected,
                                    format!("Select {name} for removal"),
                                )
                            });
                            if checkbox
                                .on_disabled_hover_text("Finish a scan to verify this copy")
                                .on_hover_text("Select for removal")
                                .changed()
                            {
                                if selected {
                                    self.checked.insert(item.path.clone());
                                } else {
                                    self.checked.remove(&item.path);
                                }
                            }
                            let name = if id == group.recommended {
                                format!("{name} · Recommended keep")
                            } else {
                                name.into_owned()
                            };
                            if ui
                                .add(
                                    egui::Button::new(name)
                                        .selected(self.comparison == id)
                                        .truncate(),
                                )
                                .on_hover_text(display_path(&item.path))
                                .clicked()
                            {
                                self.comparison = id;
                            }
                        });
                    });
                }
            });
    }

    fn show_cleanup(&mut self, ui: &mut egui::Ui) {
        let Some(report) = &self.report else { return };
        let disabled = self.locked();
        let (action, bulk) = ui
            .horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!disabled, egui::Button::new("Select all"))
                    .on_hover_text(
                        "Select verified files across all scan results, including filtered groups.",
                    )
                    .clicked()
                {
                    self.checked
                        .extend(selectable_paths(&report.groups).cloned());
                }
                if self.scan_mode == ScanMode::Duplicates
                    && (self.group_filter != GroupFilter::All || !self.group_search.trim().is_empty())
                    && ui
                        .add_enabled(!disabled, egui::Button::new("Select visible results"))
                        .on_hover_text("Replace the selection with verified files matching the current filter.")
                        .clicked()
                {
                    let visible = visible_groups(report, self.group_filter, &self.group_search, self.group_sort);
                    self.checked = selectable_paths(visible.into_iter().map(|index| &report.groups[index]))
                        .cloned()
                        .collect();
                }
                if ui
                    .add_enabled(
                        !disabled && !self.checked.is_empty(),
                        egui::Button::new("Clear selection"),
                    )
                    .clicked()
                {
                    self.checked.clear();
                }
                let count = self.checked.len();
                let clicked = ui
                    .add_enabled(!disabled && count > 0, primary("Move to Recycle Bin"))
                    .clicked();
                let (label, tooltip) = if self.scan_mode.is_shortcuts() {
                    (
                        "Recycle all shortcuts",
                        "Review all verified shortcuts. Their target images will stay in place.",
                    )
                } else if self.scan_mode == ScanMode::Damaged {
                    (
                        "Recycle all flagged images",
                        "Review all verified images flagged for possible damage.",
                    )
                } else {
                    (
                        "Recycle exact duplicates, keep recommended",
                        "Review verified exact copies while keeping every group recommendation.",
                    )
                };
                let bulk = self.scan_mode != ScanMode::WithoutPeople
                    && ui
                        .add_enabled(!disabled, egui::Button::new(label))
                        .on_hover_text(tooltip)
                        .clicked();
                if self.recycle.is_some() {
                    caption(ui, "Moving selected copies…");
                } else if count == 0 {
                    caption(
                        ui,
                        if self.scan_mode.is_shortcuts() {
                            "Select shortcuts to recycle them."
                        } else if self.scan_mode == ScanMode::Damaged {
                            "Select flagged images to recycle them."
                        } else {
                            "Select copies in a group to recycle them."
                        },
                    );
                } else {
                    ui.label(RichText::new(format!("{count} selected")).strong());
                }
                (clicked, bulk)
            })
            .inner;
        if action || bulk {
            let (items, emptied_groups) = if bulk {
                if self.scan_mode.is_shortcuts() {
                    report.plan_shortcut_cleanup()
                } else if self.scan_mode == ScanMode::Damaged {
                    report.plan_damaged_cleanup()
                } else {
                    report.plan_recommended_cleanup()
                }
            } else {
                report.plan_removal(&self.checked)
            };
            if bulk && (items.is_empty() || !emptied_groups.is_empty()) {
                self.status = if self.scan_mode.is_shortcuts() {
                    "No verified shortcuts are available to recycle.".into()
                } else if self.scan_mode == ScanMode::Damaged {
                    "No verified flagged images are available to recycle.".into()
                } else {
                    "No verified exact copies can be recycled while keeping every recommendation."
                        .into()
                };
                return;
            }
            if bulk {
                self.status.clear();
            }
            let emptied_groups = emptied_groups
                .into_iter()
                .map(|index| &report.groups[index])
                .map(|group| {
                    format!(
                        "Every copy selected in {} group · {}",
                        group.kind.to_lowercase(),
                        display_path(&group.items[group.recommended].path)
                    )
                })
                .collect();
            let survivors = report.removal_survivors(&items);
            self.confirming = Some(Confirmation {
                items,
                survivors,
                emptied_groups,
                allow_empty_groups: false,
                focus_cancel: true,
            });
        }
    }

    fn confirm_removal(&mut self, ctx: &egui::Context) {
        let Some(confirmation) = &mut self.confirming else {
            return;
        };
        let mut proceed = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("confirm-removal")).show(ctx, |ui| {
            ui.set_width(560.0_f32.min(ctx.screen_rect().width() - 40.0));
            let count = confirmation.items.len();
            let noun = match (self.scan_mode.is_shortcuts(), count) {
                (true, 1) => "shortcut",
                (true, _) => "shortcuts",
                (false, 1) => "file",
                (false, _) => "files",
            };
            title(ui, &format!("Move {count} {noun} to the Recycle Bin?"));
            caption(
                ui,
                if self.scan_mode.is_shortcuts() {
                    "Review the shortcut paths below. Their target images will stay in place."
                } else if self.scan_mode == ScanMode::WithoutPeople {
                    "The detector can miss people. Review each selected image before recycling."
                } else {
                    "Review the paths below. You can restore recycled files from the Recycle Bin."
                },
            );
            let warning_count = confirmation.emptied_groups.len();
            if warning_count > 0 {
                panel(DANGER_TINT, 10).show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "All remaining copies selected in {warning_count} {}",
                            if warning_count == 1 {
                                "group"
                            } else {
                                "groups"
                            }
                        ))
                        .color(DANGER)
                        .strong(),
                    );
                });
            }
            egui::ScrollArea::vertical()
                .id_salt("confirmation-files")
                .max_height(260.0)
                .show_rows(ui, 23.0, warning_count + count, |ui, rows| {
                    for row in rows {
                        let (label, strong) =
                            if let Some(warning) = confirmation.emptied_groups.get(row) {
                                (warning.clone(), true)
                            } else {
                                (
                                    display_path(&confirmation.items[row - warning_count].path),
                                    false,
                                )
                            };
                        let text = if strong {
                            RichText::new(&label).strong()
                        } else {
                            RichText::new(&label)
                        };
                        ui.add(egui::Label::new(text).truncate())
                            .on_hover_text(label);
                    }
                });
            if warning_count > 0 {
                caption(ui, "Keep at least one copy in each affected group, or allow whole-group recycling below.");
                ui.checkbox(
                    &mut confirmation.allow_empty_groups,
                    "Allow recycling every copy in these groups",
                );
            }
            ui.horizontal(|ui| {
                let cancel_button = ui.button("Cancel");
                if confirmation.focus_cancel {
                    cancel_button.request_focus();
                    confirmation.focus_cancel = false;
                }
                cancel = cancel_button.clicked();
                proceed = ui
                    .add_enabled(confirmation.can_recycle(), destructive("Confirm recycling"))
                    .clicked();
            });
        });
        if proceed && confirmation.can_recycle() {
            let confirmation = self.confirming.take().unwrap();
            self.removal = None;
            let (tx, rx) = mpsc::channel();
            self.recycle = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(recycle_review_batch(
                    &confirmation.items,
                    &confirmation.survivors,
                    cache_path().as_deref(),
                ));
            });
        } else if cancel || modal.should_close() {
            self.confirming = None;
        }
    }

    fn show_status(&mut self, ui: &mut egui::Ui) {
        if !self.status.is_empty() {
            ui.label(RichText::new(&self.status).color(DANGER));
        }
        if let Some(result) = &self.removal {
            let dismiss = ui
                .horizontal(|ui| {
                    ui.label(format!(
                        "{} moved to the Recycle Bin · {} failed",
                        result.moved.len(),
                        result.failed.len()
                    ));
                    ui.small_button("Dismiss").clicked()
                })
                .inner;
            if dismiss {
                self.removal = None;
            }
        }
        if let Some(result) = &self.removal {
            if let Some(error) = &result.cache_error {
                ui.label(format!("Could not update the image cache: {error}"));
            }
            egui::ScrollArea::vertical()
                .id_salt("removal-failures")
                .max_height(130.0)
                .show(ui, |ui| {
                    for (path, reason) in &result.failed {
                        ui.label(
                            RichText::new(format!("{} · {reason}", display_path(path)))
                                .color(DANGER),
                        );
                    }
                });
        }
    }
}

fn draw_thumbnail(
    ui: &mut egui::Ui,
    item: &Item,
    thumbnails: &HashMap<PathBuf, Option<egui::TextureHandle>>,
    requests: &mut Vec<PathBuf>,
    size: egui::Vec2,
) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    paint_thumbnail(ui.painter(), rect, item, thumbnails, requests, ui.visuals());
}

fn paint_thumbnail(
    painter: &egui::Painter,
    rect: egui::Rect,
    item: &Item,
    thumbnails: &HashMap<PathBuf, Option<egui::TextureHandle>>,
    requests: &mut Vec<PathBuf>,
    visuals: &egui::Visuals,
) {
    painter.rect_filled(rect, 5.0, visuals.faint_bg_color);
    match thumbnails.get(&item.path) {
        Some(Some(texture)) => {
            let image_size = texture.size_vec2();
            let scale = (rect.width() / image_size.x).min(rect.height() / image_size.y);
            painter.image(
                texture.id(),
                egui::Rect::from_center_size(rect.center(), image_size * scale),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => requests.push(item.path.clone()),
        Some(None) if rect.width() > 100.0 => {
            painter.text(
                painter.clip_rect().intersect(rect).center(),
                egui::Align2::CENTER_CENTER,
                "Preview unavailable",
                egui::FontId::proportional(14.0),
                visuals.weak_text_color(),
            );
        }
        Some(None) => {}
    }
}

fn reveal_row(ui: &egui::Ui, rows: &std::ops::Range<usize>, row: Option<usize>, height: f32) {
    if let Some(row) = row {
        let offset = (row as f32 - rows.start as f32) * (height + ui.spacing().item_spacing.y);
        let top = ui.max_rect().top() + offset;
        ui.scroll_to_rect(
            egui::Rect::from_min_size(
                egui::pos2(ui.max_rect().left(), top),
                egui::vec2(1.0, height),
            ),
            None,
        );
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll_workers(ctx);
        self.navigate_results(ctx);
        let (dropped, dropping) = ctx.input(|input| {
            (
                input
                    .raw
                    .dropped_files
                    .iter()
                    .filter_map(|file| file.path.clone())
                    .collect::<Vec<_>>(),
                !input.raw.hovered_files.is_empty(),
            )
        });
        if !self.locked() && !dropped.is_empty() {
            let before = self.roots.len();
            self.add_roots(dropped);
            if self.roots.len() == before && self.roots.is_empty() {
                self.status = "Drop a folder to add it to the scan.".into();
            } else {
                self.status.clear();
            }
        }

        egui::TopBottomPanel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(theme::HEADER)
                    .inner_margin(egui::Margin::symmetric(18, 11)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if let Some(mark) = &self.mark {
                        ui.image((mark.id(), egui::vec2(24.0, 24.0)));
                    }
                    ui.label(
                        RichText::new("ImageTwin")
                            .size(21.0)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.add_space(8.0);
                    if ui.available_width() > 388.0 {
                        let active = if self.scan.is_some() {
                            1
                        } else if self.confirming.is_some() || self.recycle.is_some() {
                            3
                        } else if self.report.is_some() {
                            2
                        } else {
                            0
                        };
                        for (index, step) in
                            ["Add folders", "Scan", "Compare", "Recycle selected copies"]
                                .iter()
                                .enumerate()
                        {
                            if index > 0 {
                                ui.label(RichText::new("/").color(theme::HEADER_MUTED));
                            }
                            let text = RichText::new(*step).size(13.0);
                            ui.label(if index == active {
                                text.color(Color32::WHITE).strong()
                            } else {
                                text.color(theme::HEADER_MUTED)
                            });
                        }
                    }
                });
            });

        self.show_commands(ctx, frame);

        if self
            .report
            .as_ref()
            .is_some_and(|report| !report.groups.is_empty())
        {
            egui::TopBottomPanel::bottom("cleanup")
                .frame(
                    egui::Frame::new()
                        .fill(SURFACE)
                        .inner_margin(egui::Margin::symmetric(18, 8))
                        .stroke(egui::Stroke::new(1.0_f32, LINE)),
                )
                .show(ctx, |ui| self.show_cleanup(ui));
        }
        if self.report.is_some() {
            let max_sidebar = (ctx.screen_rect().width() * 0.42).clamp(230.0, 440.0);
            egui::SidePanel::left("groups-panel")
                .resizable(true)
                .width_range(230.0..=max_sidebar)
                .default_width(330.0_f32.min(max_sidebar))
                .frame(
                    egui::Frame::new()
                        .fill(SURFACE)
                        .inner_margin(egui::Margin::same(12)),
                )
                .show(ctx, |ui| {
                    ui.set_min_width(ui.available_width());
                    if self.show_setup {
                        egui::ScrollArea::vertical()
                            .id_salt("workspace-options")
                            .max_height(250.0)
                            .show(ui, |ui| {
                                ui.add_enabled_ui(!self.locked(), |ui| {
                                    self.show_folders(ui);
                                    ui.label(RichText::new("Scan options").strong());
                                    self.show_scan_options(ui);
                                });
                            });
                        ui.separator();
                    }
                    self.show_groups(ui);
                });
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(CANVAS)
                    .inner_margin(egui::Margin::same(18)),
            )
            .show(ctx, |ui| {
                self.show_status(ui);
                if self.scan.is_some() {
                    self.show_progress(ui);
                } else if self.report.is_none() {
                    self.show_startup(ui, frame, dropping);
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("comparison")
                        .show(ui, |ui| self.show_review(ui));
                }
            });
        self.confirm_removal(ctx);
        self.load_previews(ctx);
    }
}

fn icon_image() -> egui::ColorImage {
    let image = image::load_from_memory(include_bytes!("../assets/imagetwin.png"))
        .expect("app icon")
        .to_rgba8();
    egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    )
}

fn main() -> eframe::Result<()> {
    let icon = icon_image();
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
                .with_inner_size([1150.0, 760.0])
                .with_min_inner_size([720.0, 520.0])
                .with_icon(egui::IconData {
                    rgba: icon
                        .pixels
                        .iter()
                        .flat_map(|pixel| pixel.to_array())
                        .collect(),
                    width: icon.size[0] as u32,
                    height: icon.size[1] as u32,
                }),
            ..Default::default()
        },
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            let mark = cc
                .egui_ctx
                .load_texture("ImageTwin", icon_image(), Default::default());
            Ok(Box::new(App {
                exclusions: read_settings(),
                hash_distance: 4,
                mark: Some(mark),
                ..Default::default()
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press_arrow(app: &mut App, key: egui::Key) {
        let ctx = egui::Context::default();
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| app.navigate_results(ctx),
        );
    }

    #[test]
    fn visible_selection_replaces_hidden_files_and_excludes_unverified_paths() {
        let folder = tempfile::tempdir().unwrap();
        for (name, side) in [("a.png", 32), ("b.png", 32), ("c.png", 64), ("d.png", 64)] {
            image::RgbImage::new(side, side)
                .save(folder.path().join(name))
                .unwrap();
        }
        let mut report = scan_for_review(
            &[folder.path().into()],
            false,
            4,
            Exclusions::default(),
            None,
            &ScanControl::default(),
        );
        assert_eq!(report.groups.len(), 2);
        report.groups[1].kind = "Visual candidate";
        report.groups[0].items[1].snapshot = None;
        let checked: HashSet<_> = selectable_paths(&report.groups).cloned().collect();
        assert_eq!(checked.len(), 3);

        let matching = &report.groups[0].items[1].path;
        let search = matching
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_uppercase();
        let visible = visible_groups(&report, GroupFilter::Exact, &search, GroupSort::ScanOrder);
        assert_eq!(visible, vec![0]);
        let checked: HashSet<_> =
            selectable_paths(visible.into_iter().map(|index| &report.groups[index]))
                .cloned()
                .collect();
        assert_eq!(
            checked,
            HashSet::from([report.groups[0].items[0].path.clone()])
        );
        assert!(
            visible_groups(&report, GroupFilter::Visual, &search, GroupSort::ScanOrder).is_empty()
        );

        let larger = (0..2)
            .max_by_key(|&index| recoverable_bytes(&report.groups[index]))
            .unwrap();
        assert_eq!(
            visible_groups(&report, GroupFilter::All, "", GroupSort::RecoverableSpace),
            vec![larger, 1 - larger],
        );
    }

    #[test]
    fn arrow_navigation_preserves_checked_files_and_respects_group_filter() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png"] {
            image::RgbImage::new(32, 32)
                .save(folder.path().join(name))
                .unwrap();
        }
        let report = scan_for_review(
            &[folder.path().into()],
            true,
            4,
            Exclusions::default(),
            None,
            &ScanControl::default(),
        );
        assert_eq!(report.groups.len(), 2);
        let checked = HashSet::from([report.groups[0].items[0].path.clone()]);
        let mut app = App {
            report: Some(report),
            group: Some(0),
            checked: checked.clone(),
            ..Default::default()
        };
        press_arrow(&mut app, egui::Key::ArrowRight);
        assert_eq!(app.comparison, 1);
        press_arrow(&mut app, egui::Key::ArrowDown);
        assert_eq!(app.group, Some(1));
        app.group_filter = GroupFilter::Exact;
        app.group = None;
        press_arrow(&mut app, egui::Key::ArrowDown);
        assert_eq!(app.group, Some(0));
        press_arrow(&mut app, egui::Key::ArrowDown);
        assert_eq!(app.group, Some(0));
        assert_eq!(app.checked, checked);
    }
}

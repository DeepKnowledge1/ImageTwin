#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText};
use imagetwin::{
    open_image, recycle_items, scan_for_review, Exclusions, Item, Removal, Report, ScanControl,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{atomic::Ordering, mpsc, Arc},
    time::{Duration, Instant},
};

const ACCENT: Color32 = Color32::from_rgb(34, 84, 186);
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

fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
        .fill(ACCENT)
        .min_size(egui::vec2(124.0, 36.0))
}

struct Confirmation {
    items: Vec<Item>,
    emptied_groups: Vec<String>,
}

#[derive(Default)]
struct App {
    roots: Vec<PathBuf>,
    visual: bool,
    hash_distance: u32,
    started: Option<Instant>,
    exclusions: Exclusions,
    report: Option<Report>,
    scan: Option<mpsc::Receiver<Report>>,
    control: Arc<ScanControl>,
    group: Option<usize>,
    comparison: usize,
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

    fn pick_folders(&mut self) {
        if let Some(paths) = rfd::FileDialog::new().pick_folders() {
            self.add_roots(paths);
        }
    }

    fn start_scan(&mut self) {
        let roots = self.roots.clone();
        let visual = self.visual;
        let hash_distance = self.hash_distance;
        self.started = Some(Instant::now());
        let exclusions = self.exclusions;
        self.control = Arc::new(ScanControl::default());
        let control = self.control.clone();
        self.report = None;
        self.group = None;
        self.checked.clear();
        self.thumbnails.clear();
        self.texture_order.clear();
        self.previews = None;
        self.removal = None;
        self.status.clear();
        let (tx, rx) = mpsc::channel();
        self.scan = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(scan_for_review(
                &roots,
                visual,
                hash_distance,
                exclusions,
                cache_path().as_deref(),
                &control,
            ));
        });
    }

    fn poll_workers(&mut self, ctx: &egui::Context) {
        if let Some(scan) = &self.scan {
            match scan.try_recv() {
                Ok(report) => {
                    self.report = Some(report);
                    self.scan = None;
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
                ui.label("Minimum image size");
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut self.exclusions.threshold)
                            .range(1..=4096)
                            .suffix(" px"),
                    )
                    .changed();
            });
        });
        ui.label(format!(
            "Skips .ico files, known thumbnail caches, and images with both sides under {} px. Small original photos can also be skipped.",
            self.exclusions.threshold
        ));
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
                    if ui.small_button("Remove").clicked() {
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

    fn show_startup(&mut self, ui: &mut egui::Ui, dropping: bool) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(28.0);
            ui.vertical_centered(|ui| {
                if let Some(mark) = &self.mark {
                    ui.image((mark.id(), egui::vec2(64.0, 64.0)));
                }
                ui.add_space(12.0);
                ui.label(
                    RichText::new("Choose folders to find duplicate images")
                        .size(28.0)
                        .strong(),
                );
                ui.label(if dropping {
                    "Drop folders to add them"
                } else {
                    "Drag folders here or browse to add them."
                });
                ui.add_space(14.0);
                if ui
                    .add_enabled_ui(!self.locked(), |ui| {
                        ui.add(if self.roots.is_empty() {
                            primary("Add folders")
                        } else {
                            egui::Button::new("Add folders")
                        })
                        .clicked()
                    })
                    .inner
                {
                    self.pick_folders();
                }
            });
            ui.add_space(22.0);
            ui.horizontal(|ui| {
                let offset = (ui.available_width() - 525.0).max(0.0) / 2.0;
                ui.add_space(offset);
                ui.vertical(|ui| {
                    ui.set_max_width(525.0);
                    ui.add_enabled_ui(!self.locked(), |ui| {
                        self.show_folders(ui);
                        ui.separator();
                        self.show_scan_options(ui);
                        ui.add_space(10.0);
                        if ui
                            .add_enabled(
                                self.roots.iter().any(|root| root.is_dir()),
                                primary("Start scan"),
                            )
                            .clicked()
                        {
                            self.start_scan();
                        }
                    });
                });
            });
        });
    }

    fn show_progress(&mut self, ui: &mut egui::Ui) {
        if self.scan.is_none() {
            return;
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(if self.control.paused() {
                "Paused"
            } else {
                self.control.phase()
            });
        });
        let scanned = self.control.scanned.load(Ordering::Relaxed);
        let skipped = self.control.skipped.load(Ordering::Relaxed);
        ui.label(format!("{scanned} scanned · {skipped} skipped"));
        let total = self.control.total.load(Ordering::Relaxed);
        let done = self.control.completed.load(Ordering::Relaxed);
        if total > 0 && self.control.phase() != "Preparing comparison" {
            let eta = self
                .started
                .filter(|_| done > 0 && !self.control.paused())
                .map_or_else(String::new, |started| {
                    let seconds = started.elapsed().as_secs_f64()
                        * total.saturating_sub(done) as f64
                        / done as f64;
                    format!("{seconds:.0}s estimated")
                });
            ui.add(egui::ProgressBar::new(done as f32 / total as f32).text(eta));
        }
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
            if ui.button("Cancel scan").clicked() {
                self.control.cancel();
            }
        });
    }

    fn show_groups(&mut self, ui: &mut egui::Ui) {
        let Some(report) = &self.report else { return };
        ui.label(RichText::new("Duplicate groups").size(19.0).strong());
        ui.label(format!(
            "{} {} · {} scanned · {} skipped",
            report.groups.len(),
            if report.groups.len() == 1 {
                "group"
            } else {
                "groups"
            },
            report.discovered,
            report.skipped
        ));
        if report.errors > 0 {
            ui.label(format!("{} scan errors", report.errors));
        }
        if report.cancelled {
            ui.label("Scan cancelled. Results are partial.");
        }
        ui.add_space(10.0);
        egui::ScrollArea::vertical().id_salt("groups").show_rows(
            ui,
            56.0,
            report.groups.len(),
            |ui, rows| {
                for index in rows {
                    let group = &report.groups[index];
                    let representative = &group.items[group.recommended];
                    let savings = group
                        .items
                        .iter()
                        .map(|item| item.bytes)
                        .sum::<u64>()
                        .saturating_sub(representative.bytes);
                    let kind = if group.kind == "Exact" {
                        "Exact duplicates"
                    } else {
                        "Visual matches"
                    };
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            draw_thumbnail(
                                ui,
                                representative,
                                &self.thumbnails,
                                &mut self.requests,
                                egui::vec2(52.0, 48.0),
                            );
                            let label = format!(
                                "{kind} · {} copies\n≈ {} if one copy is kept",
                                group.items.len(),
                                size_label(savings)
                            );
                            if ui
                                .add_sized(
                                    [ui.available_width(), 52.0],
                                    egui::Button::new(label).selected(self.group == Some(index)),
                                )
                                .clicked()
                            {
                                self.group = Some(index);
                                self.comparison = (group.recommended + 1) % group.items.len();
                            }
                        });
                    });
                }
            },
        );
    }

    fn show_review(&mut self, ui: &mut egui::Ui) {
        if self.recycle.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Moving selected copies to the Recycle Bin…");
            });
        }
        let Some(report) = &self.report else { return };
        if report.groups.is_empty() {
            ui.heading(if report.cancelled {
                "Scan cancelled"
            } else {
                "No duplicates found"
            });
            return;
        }
        let Some(index) = self.group else {
            ui.heading("Select a group to compare");
            return;
        };
        let group = &report.groups[index];
        ui.heading(if group.kind == "Exact" {
            "Exact duplicates"
        } else {
            "Visual matches"
        });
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
            .max_height(146.0)
            .show_rows(ui, 26.0, group.items.len(), |ui, rows| {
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
        ui.add_space(8.0);
        ui.columns(2, |columns| {
            for (column, id) in columns.iter_mut().zip([group.recommended, self.comparison]) {
                let item = &group.items[id];
                column.label(
                    RichText::new(if id == group.recommended {
                        "Recommended keep"
                    } else {
                        "Comparison"
                    })
                    .strong(),
                );
                let width = column.available_width();
                draw_thumbnail(
                    column,
                    item,
                    &self.thumbnails,
                    &mut self.requests,
                    egui::vec2(width, (width * 0.65).clamp(110.0, 300.0)),
                );
                let dimensions = item.dimensions.map_or_else(
                    || "Dimensions unavailable".into(),
                    |(w, h)| format!("{w} × {h} px"),
                );
                column.label(format!("{dimensions} · {}", size_label(item.bytes)));
                let path = display_path(&item.path);
                column
                    .add(egui::Label::new(&path).truncate())
                    .on_hover_text(&path);
                if column.small_button("Copy full path").clicked() {
                    column.ctx().copy_text(path);
                }
            }
        });
        ui.separator();
        if ui
            .add_enabled(
                !disabled && !self.checked.is_empty(),
                primary("Move to Recycle Bin"),
            )
            .clicked()
        {
            let mut seen = HashSet::new();
            let items = report
                .groups
                .iter()
                .flat_map(|group| &group.items)
                .filter(|item| {
                    item.snapshot.is_some()
                        && self.checked.contains(&item.path)
                        && seen.insert(item.path.clone())
                })
                .cloned()
                .collect();
            let emptied_groups = report
                .groups
                .iter()
                .filter(|group| {
                    group
                        .items
                        .iter()
                        .all(|item| self.checked.contains(&item.path))
                })
                .map(|group| {
                    format!(
                        "Every copy selected in {} group · {}",
                        group.kind.to_lowercase(),
                        display_path(&group.items[group.recommended].path)
                    )
                })
                .collect();
            self.confirming = Some(Confirmation {
                items,
                emptied_groups,
            });
        }
        if !self.checked.is_empty() {
            ui.label(format!("{} selected", self.checked.len()));
        }
    }

    fn confirm_removal(&mut self, ctx: &egui::Context) {
        let Some(confirmation) = &self.confirming else {
            return;
        };
        let mut proceed = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("confirm-removal")).show(ctx, |ui| {
            ui.set_width(560.0_f32.min(ctx.screen_rect().width() - 40.0));
            let count = confirmation.items.len();
            let noun = if count == 1 { "file" } else { "files" };
            ui.heading(format!("Move {count} {noun} to the Recycle Bin?"));
            let warning_count = confirmation.emptied_groups.len();
            if warning_count > 0 {
                ui.label(
                    RichText::new(format!(
                        "Every remaining copy is selected in {warning_count} group(s)."
                    ))
                    .strong(),
                );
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
            ui.horizontal(|ui| {
                cancel = ui.button("Cancel").clicked();
                proceed = ui.add(primary("Move to Recycle Bin")).clicked();
            });
        });
        if proceed {
            let items = self.confirming.take().unwrap().items;
            self.removal = None;
            let (tx, rx) = mpsc::channel();
            self.recycle = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(recycle_items(&items, cache_path().as_deref()));
            });
        } else if cancel || modal.should_close() {
            self.confirming = None;
        }
    }

    fn show_status(&mut self, ui: &mut egui::Ui) {
        if !self.status.is_empty() {
            ui.label(&self.status);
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
                        ui.label(format!("{} · {reason}", display_path(path)));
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
    ui.painter()
        .rect_filled(rect, 5.0, ui.visuals().faint_bg_color);
    match thumbnails.get(&item.path) {
        Some(Some(texture)) => {
            let image_size = texture.size_vec2();
            let scale = (rect.width() / image_size.x).min(rect.height() / image_size.y);
            ui.painter().image(
                texture.id(),
                egui::Rect::from_center_size(rect.center(), image_size * scale),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => requests.push(item.path.clone()),
        Some(None) if size.x > 100.0 => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Preview unavailable",
                egui::FontId::proportional(14.0),
                ui.visuals().weak_text_color(),
            );
        }
        Some(None) => {}
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll_workers(ctx);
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
        if !self.locked() {
            self.add_roots(dropped);
        }

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("ImageTwin").size(20.0).strong());
                ui.separator();
                ui.label("Add folders  /  Scan  /  Compare  /  Remove selected copies");
            });
            ui.add_space(6.0);
        });

        if self.report.is_some() {
            egui::SidePanel::left("groups-panel")
                .resizable(true)
                .width_range(245.0..=440.0)
                .default_width(300.0)
                .show(ctx, |ui| {
                    ui.add_enabled_ui(!self.locked(), |ui| {
                        ui.horizontal(|ui| {
                            if ui.button("Add folders").clicked() {
                                self.pick_folders();
                            }
                            if ui
                                .add_enabled(
                                    self.roots.iter().any(|root| root.is_dir()),
                                    egui::Button::new("Start scan"),
                                )
                                .clicked()
                            {
                                self.start_scan();
                            }
                        });
                        ui.collapsing("Folders and scan options", |ui| {
                            self.show_folders(ui);
                            self.show_scan_options(ui);
                        });
                    });
                    ui.separator();
                    self.show_groups(ui);
                });
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            self.show_status(ui);
            if self.scan.is_some() {
                ui.heading("Scanning images");
                self.show_progress(ui);
            } else if self.report.is_none() {
                self.show_startup(ui, dropping);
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
            let mut style = (*cc.egui_ctx.style()).clone();
            style.spacing.item_spacing = egui::vec2(8.0, 8.0);
            style.spacing.button_padding = egui::vec2(9.0, 5.0);
            style.visuals.selection.bg_fill = ACCENT;
            style.visuals.selection.stroke.color = Color32::WHITE;
            style.visuals.widgets.active.bg_stroke =
                egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(46, 123, 245));
            cc.egui_ctx.set_style(style);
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

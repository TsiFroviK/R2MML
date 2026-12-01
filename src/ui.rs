//! Native Rust interface for R2MML. All filesystem and network work belongs to the app worker.
use std::collections::BTreeSet;

use eframe::egui::{self, Color32, FontId, RichText, Stroke, Vec2};

use crate::catalog::Package;
use crate::install::{InstalledMod, ModUpdate};
use crate::launch::RUNTIME_VERSION;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    En,
    Ru,
}

impl Language {
    pub fn text<'a>(self, en: &'a str, ru: &'a str) -> &'a str {
        if self == Self::Ru { ru } else { en }
    }
}

pub struct UiData<'a> {
    pub language: Language,
    pub catalog: &'a [Package],
    pub installed: &'a [InstalledMod],
    pub mod_updates: &'a [ModUpdate],
    pub game_path: &'a str,
    pub status: &'a str,
    pub busy: bool,
    pub progress: Option<f32>,
    pub error: Option<&'a str>,
    pub readme: Option<&'a str>,
    pub changelog: Option<&'a str>,
    pub check_updates: bool,
    pub available_update: Option<&'a str>,
    pub update_download: Option<f32>,
}

#[derive(Clone, Debug)]
pub enum UiAction {
    Refresh,
    Install { package: String, version: String },
    UpdateMod { package: String, version: String },
    UpdateAll,
    Toggle { package: String, enabled: bool },
    Disable { package: String, mode: crate::install::DisableMode },
    Remove { package: String },
    Launch { modded: bool },
    ChooseGame,
    SaveGame(String),
    OpenUrl(String),
    OpenLogs,
    SelectPackage { package: String, version: String },
    UpdateNow,
    UpdateLater,
    IgnoreUpdates,
    SetUpdateChecks(bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Installed,
    Online,
    Settings,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Updated,
    Downloads,
    Name,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailsTab {
    Overview,
    Changelog,
    Dependencies,
}

#[derive(Clone)]
struct VersionDialog {
    package: String,
    version: String,
    updating: bool,
}

pub struct UiState {
    page: Page,
    search: String,
    sort: Sort,
    category: String,
    selected: Option<String>,
    details_tab: DetailsTab,
    download: Option<VersionDialog>,
    confirm_mod_updates: bool,
    dismissed_mod_updates: Vec<(String, String, String)>,
    remove: Option<String>,
    disable: Option<(String, Vec<String>)>,
    modded_launch_error: Option<String>,
    game_path_edit: String,
    last_game_path: String,
    styled_dark: Option<bool>,
    readme_document: crate::markdown::Document,
    changelog_document: crate::markdown::Document,
    #[cfg(debug_assertions)]
    preview_selection: Option<bool>,
    #[cfg(debug_assertions)]
    preview_disable_done: bool,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            page: Page::Installed,
            search: String::new(),
            sort: Sort::Updated,
            category: String::new(),
            selected: None,
            details_tab: DetailsTab::Overview,
            download: None,
            confirm_mod_updates: false,
            dismissed_mod_updates: Vec::new(),
            remove: None,
            disable: None,
            modded_launch_error: None,
            game_path_edit: String::new(),
            last_game_path: String::new(),
            styled_dark: None,
            readme_document: crate::markdown::Document::default(),
            changelog_document: crate::markdown::Document::default(),
            #[cfg(debug_assertions)]
            preview_selection: None,
            #[cfg(debug_assertions)]
            preview_disable_done: false,
        }
    }
}

const BLUE: Color32 = Color32::from_rgb(0, 122, 255);

impl UiState {
    pub fn selected_installed_mod(&self) -> Option<&str> {
        if self.page == Page::Installed {
            self.selected.as_deref()
        } else {
            None
        }
    }

    fn change_page(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        self.page = page;
        self.selected = None;
        self.details_tab = DetailsTab::Overview;
        self.download = None;
        self.confirm_mod_updates = false;
        self.remove = None;
        self.disable = None;
        if page != Page::Settings {
            self.search.clear();
        }
        if page == Page::Installed {
            self.category.clear();
        }
    }

    pub fn confirm_disable(&mut self, package: String, affected: Vec<String>) {
        self.download = None;
        self.confirm_mod_updates = false;
        self.remove = None;
        self.disable = Some((package, affected));
    }

    pub fn show_modded_launch_error(&mut self, log: String) {
        self.download = None;
        self.confirm_mod_updates = false;
        self.remove = None;
        self.disable = None;
        self.modded_launch_error = Some(log);
    }

    #[cfg(debug_assertions)]
    pub fn set_preview_page(&mut self, page: &str) {
        self.page = match page {
            "online" | "online-details" | "download" => Page::Online,
            "settings" => Page::Settings,
            _ => Page::Installed,
        };
        self.selected = None;
        self.search.clear();
        self.preview_selection = match page {
            "online-details" => Some(false),
            "download" => Some(true),
            _ => None,
        };
    }

    pub fn show(&mut self, ctx: &egui::Context, data: UiData<'_>) -> Vec<UiAction> {
        self.configure(ctx);
        if self.last_game_path != data.game_path {
            self.game_path_edit = data.game_path.to_owned();
            self.last_game_path = data.game_path.to_owned();
        }
        let mut actions = Vec::new();
        #[cfg(debug_assertions)]
        if !self.preview_disable_done && !data.installed.is_empty() {
            self.preview_disable_done = true;
            if let Ok(package) = std::env::var("R2MML_PREVIEW_DISABLE") {
                let state = crate::install::ProfileState {
                    installed: data.installed.to_vec(),
                    ..Default::default()
                };
                if let Ok(affected) = crate::install::disable_plan(&state, &package) {
                    self.confirm_disable(package, affected);
                }
            }
        }
        #[cfg(debug_assertions)]
        if let Some(download) = self.preview_selection {
            let preview_package = std::env::var("R2MML_PREVIEW_PACKAGE")
                .unwrap_or_else(|_| "KingEnderBrine-ProperSave".to_owned());
            if let Some(package) = data
                .catalog
                .iter()
                .find(|p| p.full_name == preview_package)
                .or_else(|| data.catalog.first())
            {
                self.select(package, &mut actions);
                match std::env::var("R2MML_PREVIEW_DETAILS_TAB").as_deref() {
                    Ok("dependencies") => self.details_tab = DetailsTab::Dependencies,
                    Ok("changelog") => self.details_tab = DetailsTab::Changelog,
                    _ => {}
                }
                if download {
                    self.download = package
                        .latest()
                        .map(|version| VersionDialog {
                            package: package.full_name.clone(),
                            version: version.version_number.clone(),
                            updating: false,
                        });
                }
                self.preview_selection = None;
            }
        }
        let lang = data.language;
        let dark = ctx.style().visuals.dark_mode;
        let sidebar_fill = if dark {
            Color32::from_rgb(27, 29, 34)
        } else {
            Color32::from_rgb(242, 243, 247)
        };
        let bg = if dark {
            Color32::from_rgb(19, 21, 25)
        } else {
            Color32::from_rgb(251, 251, 253)
        };

        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(sidebar_fill)
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().button_padding = Vec2::new(7.0, 2.0);
                ui.spacing_mut().interact_size.y = 22.0;
                if let Some(error) = data.error {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            Color32::from_rgb(230, 86, 70),
                            lang.text("Something needs attention", "Требуется внимание"),
                        );
                        ui.label(error);
                    });
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(22.0);
                    if data.busy {
                        ui.add(egui::Spinner::new().size(16.0));
                    }
                    ui.label(
                        RichText::new(if data.status.is_empty() {
                            lang.text("Ready", "Готово")
                        } else {
                            data.status
                        })
                        .size(11.0),
                    );
                    if let Some(progress) = data.progress {
                        ui.add(
                            egui::ProgressBar::new(progress.clamp(0.0, 1.0))
                                .desired_width(120.0)
                                .desired_height(8.0),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized(
                                [130.0, 22.0],
                                egui::Button::new(
                                    RichText::new(lang.text("Data & logs", "Данные и журналы"))
                                        .size(11.0),
                                ),
                            )
                            .clicked()
                        {
                            actions.push(UiAction::OpenLogs);
                        }
                    });
                });
            });

        egui::SidePanel::left("navigation")
            .exact_width(224.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(sidebar_fill).inner_margin(18))
            .show(ctx, |ui| {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    logo(ui, 42.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("R2MML").size(24.0).strong());
                        ui.label(RichText::new("Risk of Rain 2").size(11.0).weak());
                    });
                });
                ui.add_space(26.0);
                ui.add_enabled_ui(!data.busy && !data.game_path.is_empty(), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        if ui
                            .add_sized(
                                [151.0, 38.0],
                                egui::Button::new(
                                    RichText::new(
                                        lang.text("▶  Play modded", "▶  Запуск с модами"),
                                    )
                                    .color(Color32::WHITE),
                                )
                                .fill(BLUE)
                                .corner_radius(9),
                            )
                            .clicked()
                        {
                            actions.push(UiAction::Launch { modded: true });
                        }
                        ui.menu_button(RichText::new("...").size(17.0), |ui| {
                            if ui
                                .button(lang.text("▶  Play vanilla", "▶  Без модов"))
                                .clicked()
                            {
                                actions.push(UiAction::Launch { modded: false });
                                ui.close();
                            }
                        });
                    });
                });
                ui.add_space(28.0);
                ui.label(
                    RichText::new(lang.text("LIBRARY", "БИБЛИОТЕКА"))
                        .size(10.0)
                        .strong()
                        .weak(),
                );
                ui.add_space(7.0);
                if navigation(
                    ui,
                    NavigationIcon::Folder,
                    lang.text("Installed", "Установлено"),
                    Some(data.installed.len()),
                    self.page == Page::Installed,
                ) {
                    self.change_page(Page::Installed);
                }
                if navigation(
                    ui,
                    NavigationIcon::Globe,
                    lang.text("Online", "Каталог"),
                    Some(data.catalog.len()),
                    self.page == Page::Online,
                ) {
                    self.change_page(Page::Online);
                }
                ui.add_space(18.0);
                ui.separator();
                ui.add_space(10.0);
                if navigation(
                    ui,
                    NavigationIcon::Gear,
                    lang.text("Settings", "Настройки"),
                    None,
                    self.page == Page::Settings,
                ) {
                    self.change_page(Page::Settings);
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("R2MML {}", env!("CARGO_PKG_VERSION")))
                            .size(11.0)
                            .weak(),
                    );
                });
            });

        if self.page != Page::Settings {
            if let Some(name) = self.selected.clone() {
                let package = data.catalog.iter().find(|p| p.full_name == name);
                let installed = data.installed.iter().find(|p| p.full_name == name);
                if package.is_some() || installed.is_some() {
                    egui::SidePanel::right("details")
                        .default_width(350.0)
                        .min_width(290.0)
                        .max_width(470.0)
                        .frame(egui::Frame::new().fill(bg).inner_margin(22))
                        .show(ctx, |ui| {
                            self.details(ui, &data, package, installed, &mut actions)
                        });
                }
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(bg).inner_margin(24))
            .show(ctx, |ui| match self.page {
                Page::Settings => self.settings(ui, &data, &mut actions),
                Page::Installed | Page::Online => self.library(ui, &data, &mut actions),
            });
        self.download_dialog(ctx, &data, &mut actions);
        self.mod_updates_dialog(ctx, &data, &mut actions);
        self.remove_dialog(ctx, &data, &mut actions);
        self.disable_dialog(ctx, &data, &mut actions);
        self.modded_launch_error_dialog(ctx, lang, &mut actions);
        if self.download.is_none()
            && !self.confirm_mod_updates
            && self.remove.is_none()
            && self.disable.is_none()
            && self.modded_launch_error.is_none()
        {
            self.update_dialog(ctx, &data, &mut actions);
        }
        actions
    }

    fn configure(&mut self, ctx: &egui::Context) {
        let dark = ctx.style().visuals.dark_mode;
        if self.styled_dark == Some(dark) {
            return;
        }
        let mut style = (*ctx.style()).clone();
        style.spacing.item_spacing = Vec2::new(10.0, 10.0);
        style.spacing.button_padding = Vec2::new(12.0, 8.0);
        style.spacing.interact_size.y = 30.0;
        style.visuals.selection.bg_fill = BLUE.gamma_multiply(0.23);
        style.visuals.selection.stroke = Stroke::new(1.0_f32, BLUE);
        style.visuals.hyperlink_color = BLUE;
        style.visuals.override_text_color = Some(if dark {
            Color32::from_rgb(231, 233, 238)
        } else {
            Color32::from_rgb(33, 35, 39)
        });
        style.visuals.weak_text_color = Some(if dark {
            Color32::from_rgb(147, 151, 156)
        } else {
            Color32::from_rgb(102, 107, 114)
        });
        style.visuals.widgets.inactive.corner_radius = 8.into();
        style.visuals.widgets.hovered.corner_radius = 8.into();
        style.visuals.widgets.active.corner_radius = 8.into();
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, FontId::proportional(11.0));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, FontId::proportional(26.0));
        ctx.set_style(style);
        self.styled_dark = Some(dark);
    }

    fn library(&mut self, ui: &mut egui::Ui, data: &UiData<'_>, actions: &mut Vec<UiAction>) {
        let lang = data.language;
        let online = self.page == Page::Online;
        ui.horizontal(|ui| {
            ui.heading(if online {
                lang.text("Discover mods", "Найдите новые моды")
            } else {
                lang.text("Your collection", "Ваша коллекция")
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !data.busy,
                        egui::Button::new(lang.text("Refresh", "Обновить")),
                    )
                    .clicked()
                {
                    actions.push(UiAction::Refresh);
                }
            });
        });
        ui.label(
            RichText::new(if online {
                lang.text(
                    "Thunderstore · Risk of Rain 2",
                    "Thunderstore · Risk of Rain 2",
                )
            } else {
                lang.text(
                    "Choose what joins your next run.",
                    "Выберите моды для следующего забега.",
                )
            })
            .weak(),
        );
        ui.add_space(15.0);
        if !online {
            self.mod_update_banner(ui, data);
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(lang.text("Search mods, authors…", "Поиск модов, авторов…"))
                .desired_width(f32::INFINITY)
                .margin(Vec2::new(12.0, 9.0)),
        );
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("sort")
                .selected_text(match self.sort {
                    Sort::Updated => lang.text("Recently updated", "Недавно обновлённые"),
                    Sort::Downloads => lang.text("Most downloaded", "По скачиваниям"),
                    Sort::Name => lang.text("Name A–Z", "По имени"),
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.sort,
                        Sort::Updated,
                        lang.text("Recently updated", "Недавно обновлённые"),
                    );
                    ui.selectable_value(
                        &mut self.sort,
                        Sort::Downloads,
                        lang.text("Most downloaded", "По скачиваниям"),
                    );
                    ui.selectable_value(
                        &mut self.sort,
                        Sort::Name,
                        lang.text("Name A–Z", "По имени"),
                    );
                });
            if online {
                let categories: BTreeSet<&str> = data
                    .catalog
                    .iter()
                    .flat_map(|p| p.categories.iter().map(String::as_str))
                    .collect();
                egui::ComboBox::from_id_salt("category")
                    .selected_text(if self.category.is_empty() {
                        lang.text("All categories", "Все категории")
                    } else {
                        &self.category
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.category,
                            String::new(),
                            lang.text("All categories", "Все категории"),
                        );
                        for category in categories {
                            ui.selectable_value(&mut self.category, category.to_owned(), category);
                        }
                    });
            }
        });
        ui.add_space(10.0);
        let needle = self.search.to_lowercase();
        if online {
            let mut packages: Vec<&Package> = data
                .catalog
                .iter()
                .filter(|p| {
                    let hay = format!(
                        "{} {} {}",
                        p.name,
                        p.owner,
                        p.latest().map(|v| v.description.as_str()).unwrap_or("")
                    )
                    .to_lowercase();
                    hay.contains(&needle)
                        && (self.category.is_empty() || p.categories.contains(&self.category))
                })
                .collect();
            packages.sort_by(|a, b| match self.sort {
                Sort::Updated => b
                    .date_updated
                    .cmp(&a.date_updated)
                    .then_with(|| a.name.cmp(&b.name)),
                Sort::Downloads => b
                    .total_downloads()
                    .cmp(&a.total_downloads())
                    .then_with(|| a.name.cmp(&b.name)),
                Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            });
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    packages.len(),
                    lang.text("packages", "модов")
                ))
                .small()
                .weak(),
            );
            if packages.is_empty() {
                empty(
                    ui,
                    lang,
                    if data.catalog.is_empty() {
                        lang.text("A whole new way to play", "Новые возможности для игры")
                    } else {
                        lang.text("No matches", "Ничего не найдено")
                    },
                    if data.catalog.is_empty() {
                        lang.text(
                            "Refresh to load the Thunderstore catalog.",
                            "Нажмите «Обновить», чтобы загрузить каталог Thunderstore.",
                        )
                    } else {
                        lang.text(
                            "Try another name or category.",
                            "Попробуйте другое имя или категорию.",
                        )
                    },
                );
            }
            egui::ScrollArea::vertical()
                .id_salt("online_scroll")
                .auto_shrink([false, false])
                .show_rows(ui, 82.0, packages.len(), |ui, range| {
                    for index in range {
                        let package = packages[index];
                        let version = package.latest();
                        let installed = data
                            .installed
                            .iter()
                            .any(|p| p.full_name == package.full_name);
                        if package_row(
                            ui,
                            &package.full_name,
                            &package.name,
                            &package.owner,
                            version.map(|v| v.version_number.as_str()).unwrap_or(""),
                            version.map(|v| v.icon.as_str()).unwrap_or(""),
                            version.map(|v| v.description.as_str()).unwrap_or(""),
                            self.selected.as_deref() == Some(&package.full_name),
                            if installed {
                                Some(lang.text("Installed", "Установлен"))
                            } else {
                                None
                            },
                            None,
                            false,
                            data.busy,
                            lang,
                        )
                        .0
                        {
                            self.select(package, actions);
                        }
                    }
                });
        } else {
            let mut installed: Vec<&InstalledMod> = data
                .installed
                .iter()
                .filter(|p| {
                    format!("{} {}", p.name, p.owner)
                        .to_lowercase()
                        .contains(&needle)
                })
                .collect();
            installed.sort_by(|a, b| {
                let a_catalog = data.catalog.iter().find(|p| p.full_name == a.full_name);
                let b_catalog = data.catalog.iter().find(|p| p.full_name == b.full_name);
                let order = match self.sort {
                    Sort::Updated => b_catalog
                        .map(|p| &p.date_updated)
                        .cmp(&a_catalog.map(|p| &p.date_updated)),
                    Sort::Downloads => b_catalog
                        .map(|p| p.total_downloads())
                        .cmp(&a_catalog.map(|p| p.total_downloads())),
                    Sort::Name => std::cmp::Ordering::Equal,
                };
                order.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    installed.len(),
                    lang.text("installed", "установлено")
                ))
                .small()
                .weak(),
            );
            if installed.is_empty() {
                empty(
                    ui,
                    lang,
                    lang.text("Make it your game", "Играйте по-своему"),
                    lang.text(
                        "Find a mod in Online. Its dependencies come along automatically.",
                        "Выберите мод в каталоге. Зависимости установятся автоматически.",
                    ),
                );
                if ui
                    .button(lang.text("Browse Thunderstore", "Открыть каталог"))
                    .clicked()
                {
                    self.change_page(Page::Online);
                }
            }
            egui::ScrollArea::vertical()
                .id_salt("installed_scroll")
                .auto_shrink([false, false])
                .show_rows(ui, 82.0, installed.len(), |ui, range| {
                    for index in range {
                        let item = installed[index];
                        let update = data.mod_updates.iter().find(|update| update.full_name == item.full_name);
                        let (selected, toggle, update_clicked) = package_row(
                            ui,
                            &item.full_name,
                            &item.name,
                            &item.owner,
                            if item.full_name == "bbepis-BepInExPack" {
                                RUNTIME_VERSION
                            } else {
                                &item.version
                            },
                            &item.icon,
                            &item.description,
                            self.selected.as_deref() == Some(&item.full_name),
                            if item.full_name == "bbepis-BepInExPack" {
                                Some(lang.text("macOS runtime", "Среда macOS"))
                            } else if item.explicit {
                                None
                            } else {
                                Some(lang.text("Dependency", "Зависимость"))
                            },
                            Some(item.enabled),
                            update.is_some(),
                            data.busy,
                            lang,
                        );
                        if let Some(enabled) = toggle {
                            actions.push(UiAction::Toggle {
                                package: item.full_name.clone(),
                                enabled,
                            });
                        }
                        if let Some(update) = update.filter(|_| update_clicked) {
                            self.download = Some(VersionDialog {
                                package: update.full_name.clone(),
                                version: update.latest_version.clone(),
                                updating: true,
                            });
                        }
                        if selected {
                            self.selected = Some(item.full_name.clone());
                            self.details_tab = DetailsTab::Overview;
                            actions.push(UiAction::SelectPackage {
                                package: item.full_name.clone(),
                                version: item.version.clone(),
                            });
                        }
                    }
                });
        }
    }

    fn mod_update_banner(&mut self, ui: &mut egui::Ui, data: &UiData<'_>) {
        let unchanged = self.dismissed_mod_updates.len() == data.mod_updates.len()
            && self.dismissed_mod_updates.iter().zip(data.mod_updates).all(
                |((package, current, latest), update)| {
                    package == &update.full_name
                        && current == &update.installed_version
                        && latest == &update.latest_version
                },
            );
        if unchanged {
            return;
        }
        self.dismissed_mod_updates.clear();
        if data.mod_updates.is_empty() {
            return;
        }
        let lang = data.language;
        egui::Frame::new()
            .fill(BLUE.gamma_multiply(if ui.visuals().dark_mode { 0.21 } else { 0.12 }))
            .corner_radius(10)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let (icon, _) = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::hover());
                    cloud_update_icon(ui.painter(), icon.center(), ui.visuals().text_color());
                    ui.label(RichText::new(format!(
                        "{} ({})",
                        lang.text("Mod updates available", "Доступны обновления модов"),
                        data.mod_updates.len(),
                    )).strong());
                    if ui.add_enabled(
                        !data.busy,
                        egui::Button::new(lang.text("Update all", "Обновить все")),
                    ).clicked() {
                        self.confirm_mod_updates = true;
                    }
                    let dismiss_label = lang.text("Dismiss update banner", "Скрыть уведомление об обновлениях");
                    let dismiss = ui.button("×").on_hover_text(dismiss_label);
                    dismiss.widget_info(|| egui::WidgetInfo::labeled(
                        egui::WidgetType::Button, true, dismiss_label,
                    ));
                    if dismiss.clicked() {
                        self.dismissed_mod_updates = data.mod_updates.iter().map(|update| (
                            update.full_name.clone(),
                            update.installed_version.clone(),
                            update.latest_version.clone(),
                        )).collect();
                    }
                });
            });
        ui.add_space(4.0);
    }

    fn select(&mut self, package: &Package, actions: &mut Vec<UiAction>) {
        self.selected = Some(package.full_name.clone());
        self.details_tab = DetailsTab::Overview;
        if let Some(version) = package.latest() {
            actions.push(UiAction::SelectPackage {
                package: package.full_name.clone(),
                version: version.version_number.clone(),
            });
        }
    }

    fn details(
        &mut self,
        ui: &mut egui::Ui,
        data: &UiData<'_>,
        package: Option<&Package>,
        installed: Option<&InstalledMod>,
        actions: &mut Vec<UiAction>,
    ) {
        let lang = data.language;
        let runtime_package = package
            .map(|p| p.full_name.as_str())
            .or_else(|| installed.map(|p| p.full_name.as_str()))
            == Some("bbepis-BepInExPack");
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        ui.spacing_mut().button_padding = Vec2::new(8.0, 5.0);
        ui.spacing_mut().interact_size.y = 26.0;
        let version = package.and_then(|p| {
            if self.page == Page::Installed {
                installed
                    .and_then(|item| p.versions.iter().find(|v| v.version_number == item.version))
                    .or_else(|| p.latest())
            } else {
                p.latest()
            }
        });
        let name = package
            .map(|p| p.name.as_str())
            .or_else(|| installed.map(|p| p.name.as_str()))
            .unwrap_or("");
        let owner = package
            .map(|p| p.owner.as_str())
            .or_else(|| installed.map(|p| p.owner.as_str()))
            .unwrap_or("");
        let icon = version
            .map(|v| v.icon.as_str())
            .or_else(|| installed.map(|p| p.icon.as_str()))
            .unwrap_or("");
        ui.horizontal(|ui| {
            mod_icon(ui, icon, name, 40.0);
            let text_width = (ui.available_width() - 32.0).max(0.0);
            ui.allocate_ui_with_layout(
                Vec2::new(text_width, 40.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.set_width(text_width);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.add(
                        egui::Label::new(RichText::new(name.replace('_', " ")).size(19.0).strong())
                            .truncate(),
                    )
                    .on_hover_text(name);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{} {}", lang.text("by", "Автор:"), owner))
                                .size(11.0)
                                .weak(),
                        )
                        .truncate(),
                    );
                },
            );
            if ui
                .add_sized([26.0, 26.0], egui::Button::new("×"))
                .on_hover_text(lang.text("Close details", "Закрыть описание"))
                .clicked()
            {
                self.selected = None;
            }
        });
        ui.add_space(4.0);
        if let Some(version) = version {
            compact_description(ui, &version.description);
            if let Some(package) = package {
                ui.label(
                    RichText::new(format!(
                        "{} {} · {} {}",
                        compact_count(package.total_downloads()),
                        lang.text("downloads", "скачиваний"),
                        if runtime_package && self.page == Page::Installed {
                            lang.text("dependency", "зависимость")
                        } else {
                            lang.text("version", "версия")
                        },
                        version.version_number,
                    ))
                    .size(11.0)
                    .weak(),
                );
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        lang.text("Updated", "Обновлён"),
                        package
                            .date_updated
                            .split('T')
                            .next()
                            .unwrap_or(&package.date_updated)
                    ))
                    .small()
                    .weak(),
                );
            }
        } else if let Some(installed) = installed {
            compact_description(ui, &installed.description);
        }
        if runtime_package {
            ui.label(
                RichText::new(format!("BepInEx {RUNTIME_VERSION} · macOS"))
                    .size(11.0)
                    .strong(),
            )
            .on_hover_text(lang.text(
                "R2MML provides this dependency with the native macOS runtime.",
                "R2MML предоставляет эту зависимость через нативную среду macOS.",
            ));
        }
        ui.add_space(4.0);
        ui.add_enabled_ui(!data.busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                if let Some(package) = package {
                    if let Some(version) = version {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(if installed.is_some() {
                                        lang.text("Change version…", "Выбрать версию…")
                                    } else {
                                        lang.text("Download…", "Скачать…")
                                    })
                                    .color(Color32::WHITE),
                                )
                                .fill(BLUE),
                            )
                            .clicked()
                        {
                            self.download = Some(VersionDialog {
                                package: package.full_name.clone(),
                                version: version.version_number.clone(),
                                updating: false,
                            });
                        }
                    }
                    if ui.link("Thunderstore ↗").clicked() {
                        actions.push(UiAction::OpenUrl(package.package_url.clone()));
                    }
                }
                if let Some(item) = installed {
                    if ui
                        .button(
                            RichText::new(lang.text("Uninstall", "Удалить"))
                                .color(Color32::from_rgb(230, 86, 70)),
                        )
                        .clicked()
                    {
                        self.remove = Some(item.full_name.clone());
                    }
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.details_tab, DetailsTab::Overview, "README");
            ui.selectable_value(
                &mut self.details_tab,
                DetailsTab::Changelog,
                lang.text("Changelog", "Изменения"),
            );
            let count = installed
                .map(|p| p.dependencies.len())
                .or_else(|| version.map(|v| v.dependencies.len()))
                .unwrap_or(0);
            ui.selectable_value(
                &mut self.details_tab,
                DetailsTab::Dependencies,
                format!("{} ({count})", lang.text("Dependencies", "Зависимости")),
            );
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("readme_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| match self.details_tab {
                DetailsTab::Overview => match data.readme {
                    Some(text) => self.readme_document.show(ui, text),
                    None => {
                        ui.label(
                            RichText::new(lang.text(
                                "Select a mod to load its README.",
                                "Описание мода загружается при выборе.",
                            ))
                            .weak(),
                        );
                    }
                },
                DetailsTab::Changelog => match data.changelog {
                    Some(text) if !text.trim().is_empty() => self.changelog_document.show(ui, text),
                    Some(_) => {
                        ui.label(lang.text(
                            "No changelog was provided for this version.",
                            "Для этой версии список изменений не опубликован.",
                        ));
                    }
                    None => {
                        ui.label(
                            RichText::new(lang.text("Loading changelog…", "Загрузка изменений…"))
                                .weak(),
                        );
                    }
                },
                DetailsTab::Dependencies => {
                    let dependencies = installed
                        .map(|p| p.dependencies.as_slice())
                        .or_else(|| version.map(|v| v.dependencies.as_slice()))
                        .unwrap_or(&[]);
                    if dependencies.is_empty() {
                        ui.label(lang.text(
                            "No additional dependencies.",
                            "Дополнительных зависимостей нет.",
                        ));
                    }
                    for (index, dependency) in dependencies.iter().enumerate() {
                        if let Some(package) =
                            dependency_card(ui, lang, dependency, data.catalog, actions, index == 0)
                        {
                            self.select(package, actions);
                        }
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(lang.text(
                            "Required packages are installed automatically.",
                            "Необходимые пакеты устанавливаются автоматически.",
                        ))
                        .small()
                        .weak(),
                    );
                }
            });
    }

    fn settings(&mut self, ui: &mut egui::Ui, data: &UiData<'_>, actions: &mut Vec<UiAction>) {
        let lang = data.language;
        ui.heading(lang.text("Settings", "Настройки"));
        ui.label(
            RichText::new(lang.text(
                "A separate home for your mods.",
                "Отдельное место для ваших модов.",
            ))
            .weak(),
        );
        ui.add_space(26.0);
        egui::Frame::group(ui.style())
            .inner_margin(20)
            .corner_radius(14)
            .show(ui, |ui| {
                ui.set_min_width((ui.available_width() - 4.0).max(250.0));
                ui.label(
                    RichText::new(lang.text("Risk2Mac application", "Приложение Risk2Mac"))
                        .strong(),
                );
                ui.label(lang.text(
                    "Choose the native Risk of Rain 2.app created with Risk2Mac.",
                    "Выберите нативное приложение Risk of Rain 2.app, собранное через Risk2Mac.",
                ));
                ui.add_space(8.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.game_path_edit)
                        .desired_width(f32::INFINITY)
                        .hint_text("/Applications/Risk of Rain 2.app"),
                );
                ui.add_enabled_ui(!data.busy, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .button(lang.text("Choose application…", "Выбрать приложение…"))
                            .clicked()
                        {
                            actions.push(UiAction::ChooseGame);
                        }
                        if ui
                            .button(lang.text("Save path", "Сохранить путь"))
                            .clicked()
                        {
                            actions.push(UiAction::SaveGame(self.game_path_edit.trim().to_owned()));
                        }
                    });
                });
            });
        ui.add_space(16.0);
        egui::Frame::group(ui.style())
            .inner_margin(20)
            .corner_radius(14)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(lang.text("Check for updates", "Проверять обновления"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled_ui(!data.busy, |ui| {
                            toggle_switch(ui, data.check_updates, lang).clicked()
                        }).inner {
                            actions.push(UiAction::SetUpdateChecks(!data.check_updates));
                        }
                    });
                });
            });
        ui.add_space(16.0);
        ui.label(format!(
            "{}: {}",
            lang.text("Interface language", "Язык интерфейса"),
            lang.text("English", "Русский")
        ));
    }

    pub(crate) fn update_dialog(&self, ctx: &egui::Context, data: &UiData<'_>, actions: &mut Vec<UiAction>) {
        let lang = data.language;
        let version = data.available_update;
        let progress = data.update_download;
        if progress.is_none() && (data.busy || version.is_none()) {
            return;
        }
        let modal = egui::Modal::new(egui::Id::new("app_update")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(250.0, 450.0));
            if let Some(fraction) = progress {
                ui.heading(lang.text("Updating R2MML", "Обновление R2MML"));
                ui.add_space(8.0);
                ui.label(if fraction < 1.0 {
                    lang.text("Downloading the disk image…", "Скачивание образа DMG…")
                } else {
                    lang.text("Verifying and installing…", "Проверка и установка…")
                });
                ui.add(egui::ProgressBar::new(fraction).show_percentage());
                return false;
            }
            ui.heading(lang.text("R2MML update available", "Доступно обновление R2MML"));
            ui.add_space(6.0);
            if let Some(version) = version {
                ui.label(format!("R2MML {} -> {version}", env!("CARGO_PKG_VERSION")));
            }
            ui.label(lang.text(
                "R2MML will install the update and restart.",
                "R2MML установит обновление и перезапустится.",
            ));
            ui.add_space(12.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(
                    RichText::new(lang.text("Update", "Обновить")).color(Color32::WHITE),
                ).fill(BLUE)).clicked() {
                    actions.push(UiAction::UpdateNow);
                    return true;
                }
                if ui.button(lang.text("Later", "Позже")).clicked() {
                    actions.push(UiAction::UpdateLater);
                    return true;
                }
                if ui.button(lang.text("Don't remind me", "Не напоминать")).clicked() {
                    actions.push(UiAction::IgnoreUpdates);
                    return true;
                }
                false
            }).inner
        });
        if progress.is_none() && !modal.inner && modal.should_close() {
            actions.push(UiAction::UpdateLater);
        }
    }

    fn download_dialog(
        &mut self,
        ctx: &egui::Context,
        data: &UiData<'_>,
        actions: &mut Vec<UiAction>,
    ) {
        let Some(mut selection) = self.download.take() else {
            return;
        };
        let Some(package) = data.catalog.iter().find(|p| p.full_name == selection.package) else {
            return;
        };
        let update = if selection.updating {
            let Some(update) = data.mod_updates.iter().find(|entry| entry.full_name == selection.package) else {
                return;
            };
            if !update.versions.contains(&selection.version) {
                selection.version.clone_from(&update.latest_version);
            }
            Some(update)
        } else {
            None
        };
        let versions: Vec<&str> = match update {
            Some(entry) => entry.versions.iter().map(String::as_str).collect(),
            None => package.versions.iter().filter(|v| v.is_active).map(|v| v.version_number.as_str()).collect(),
        };
        let lang = data.language;
        let mut close = false;
        let modal =
            egui::Modal::new(egui::Id::new("download_modal")).show(ctx, |ui| {
                ui.set_width(440.0);
                ui.heading(if selection.updating {
                    lang.text("Update mod", "Обновление мода")
                } else {
                    lang.text("Add to your collection", "Добавить в коллекцию")
                });
                ui.label(
                    RichText::new(package.name.replace('_', " "))
                        .size(19.0)
                        .strong(),
                );
                if let Some(entry) = update {
                    ui.label(RichText::new(format!(
                        "{} -> {}",
                        entry.installed_version, selection.version
                    )).strong());
                }
                ui.label(
                    RichText::new(lang.text(
                        "Choose a version. R2MML will include its required dependencies.",
                        "Выберите версию. R2MML также установит необходимые зависимости.",
                    ))
                    .weak(),
                );
                ui.add_space(16.0);
                egui::ComboBox::from_id_salt("download_version")
                    .width(200.0)
                    .selected_text(&selection.version)
                    .show_ui(ui, |ui| {
                        for version in &versions {
                            ui.selectable_value(&mut selection.version, (*version).to_owned(), *version);
                        }
                    });
                if let Some(version) = package
                    .versions
                    .iter()
                    .find(|v| v.version_number == selection.version)
                {
                    let latest = package.latest().is_some_and(|v| v.version_number == selection.version);
                    if latest {
                        ui.colored_label(Color32::from_rgb(45, 160, 95),
                            lang.text("Latest version", "Последняя версия"));
                    } else if update.is_some_and(|entry| entry.latest_version == selection.version) {
                        ui.colored_label(Color32::from_rgb(45, 160, 95),
                            lang.text("Latest compatible version", "Последняя совместимая версия"));
                    }
                    ui.label(format!(
                        "{} · {} {}",
                        size_label(version.file_size),
                        version.dependencies.len(),
                        lang.text("dependencies", "зависимостей")
                    ));
                }
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !data.busy && versions.contains(&selection.version.as_str()),
                            egui::Button::new(
                                RichText::new(if selection.updating {
                                    lang.text("Update with dependencies", "Обновить с зависимостями")
                                } else {
                                    lang.text("Install with dependencies", "Установить с зависимостями")
                                })
                                .color(Color32::WHITE),
                            )
                            .fill(BLUE),
                        )
                        .clicked()
                    {
                        let package = selection.package.clone();
                        let version = selection.version.clone();
                        actions.push(if selection.updating {
                            UiAction::UpdateMod { package, version }
                        } else {
                            UiAction::Install { package, version }
                        });
                        close = true;
                    }
                    if ui.button(lang.text("Cancel", "Отмена")).clicked() {
                        close = true;
                    }
                });
            });
        self.download = if close || modal.should_close() {
            None
        } else {
            Some(selection)
        };
    }

    fn mod_updates_dialog(
        &mut self,
        ctx: &egui::Context,
        data: &UiData<'_>,
        actions: &mut Vec<UiAction>,
    ) {
        if !self.confirm_mod_updates || data.mod_updates.is_empty() {
            self.confirm_mod_updates = false;
            return;
        }
        let lang = data.language;
        let width = (ctx.content_rect().width() - 64.0).clamp(260.0, 520.0);
        let list_height = (ctx.content_rect().height() - 220.0).clamp(80.0, 340.0);
        let modal = egui::Modal::new(egui::Id::new("mod_updates_modal")).show(ctx, |ui| {
            ui.set_width(width);
            ui.heading(format!(
                "{} ({})",
                lang.text("Update all mods?", "Обновить все моды?"),
                data.mod_updates.len(),
            ));
            ui.label(RichText::new(lang.text(
                "Required dependencies will also be installed.",
                "Необходимые зависимости тоже будут установлены.",
            )).weak());
            egui::ScrollArea::vertical()
                .id_salt("pending_mod_updates")
                .max_height(list_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for entry in data.mod_updates {
                        ui.horizontal(|ui| {
                            let icon = data.installed.iter()
                                .find(|item| item.full_name == entry.full_name)
                                .map_or("", |item| item.icon.as_str());
                            mod_icon(ui, icon, &entry.name, 32.0);
                            ui.vertical(|ui| {
                                ui.add(egui::Label::new(RichText::new(entry.name.replace('_', " ")).strong())
                                    .truncate())
                                    .on_hover_text(&entry.full_name);
                                ui.label(RichText::new(format!(
                                    "{} -> {}", entry.installed_version, entry.latest_version,
                                )).small().weak());
                            });
                        });
                        ui.separator();
                    }
                });
            ui.horizontal(|ui| {
                if ui.add_enabled(
                    !data.busy,
                    egui::Button::new(RichText::new(lang.text("Update all", "Обновить все"))
                        .color(Color32::WHITE))
                        .fill(BLUE),
                ).clicked() {
                    actions.push(UiAction::UpdateAll);
                    return true;
                }
                ui.button(lang.text("Cancel", "Отмена")).clicked()
            }).inner
        });
        if modal.inner || modal.should_close() {
            self.confirm_mod_updates = false;
        }
    }

    fn disable_dialog(
        &mut self,
        ctx: &egui::Context,
        data: &UiData<'_>,
        actions: &mut Vec<UiAction>,
    ) {
        let Some((package, affected)) = self.disable.clone() else {
            return;
        };
        let lang = data.language;
        let mut close = false;
        let width = (ctx.content_rect().width() - 64.0).clamp(260.0, 540.0);
        let list_height = (ctx.content_rect().height().min(700.0) - 370.0).clamp(80.0, 330.0);
        let modal = egui::Modal::new(egui::Id::new("disable_modal")).show(ctx, |ui| {
            ui.set_width(width);
            ui.heading(lang.text("Disable this dependency?", "Отключить зависимость?"));
            ui.add(egui::Label::new(RichText::new(&package).strong()).truncate())
                .on_hover_text(&package);
            ui.add_space(8.0);
            egui::Frame::new()
                .fill(Color32::from_rgb(220, 158, 35).gamma_multiply(0.16))
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.label(lang.text(
                        "Other enabled mods depend on this mod. Disable all to turn them off together. Disabling only this mod may prevent dependent mods from loading or cause errors.",
                        "Другие включённые моды зависят от этого мода. Выберите «Отключить все», чтобы отключить их вместе. Если отключить только этот мод, зависимые моды могут не загрузиться или работать с ошибками.",
                    ));
                });
            ui.add_space(8.0);
            ui.label(RichText::new(format!(
                "{} ({})",
                lang.text("Mods to disable", "Моды для отключения"),
                affected.len(),
            )).strong());
            egui::ScrollArea::vertical()
                .id_salt("disable_affected_mods")
                .max_height(list_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for name in &affected {
                        let installed = data.installed.iter().find(|item| item.full_name == *name);
                        ui.horizontal(|ui| {
                            if let Some(item) = installed {
                                mod_icon(ui, &item.icon, &item.name, 30.0);
                                ui.vertical(|ui| {
                                    ui.add(egui::Label::new(RichText::new(item.name.replace('_', " ")).strong()).truncate())
                                        .on_hover_text(name);
                                    ui.add(egui::Label::new(RichText::new(format!("{} · {}", item.owner, item.version)).small().weak()).truncate());
                                });
                            } else {
                                ui.add(egui::Label::new(name).truncate()).on_hover_text(name);
                            }
                        });
                        ui.separator();
                    }
                });
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!data.busy, egui::Button::new(
                    RichText::new(lang.text("Disable all", "Отключить все")).color(Color32::WHITE),
                ).fill(BLUE)).on_hover_text(lang.text("Recommended", "Рекомендуется")).clicked() {
                    actions.push(UiAction::Disable {
                        package: package.clone(),
                        mode: crate::install::DisableMode::AllDependents,
                    });
                    close = true;
                }
                if ui.add_enabled(!data.busy, egui::Button::new(lang.text(
                    "Disable only this mod", "Отключить только этот мод",
                ))).clicked() {
                    actions.push(UiAction::Disable {
                        package: package.clone(),
                        mode: crate::install::DisableMode::OnlySelected,
                    });
                    close = true;
                }
                if ui.button(lang.text("Cancel", "Отмена")).clicked() {
                    close = true;
                }
            });
        });
        if close || modal.should_close() {
            self.disable = None;
        }
    }

    fn modded_launch_error_dialog(
        &mut self,
        ctx: &egui::Context,
        lang: Language,
        actions: &mut Vec<UiAction>,
    ) {
        let Some(log) = &self.modded_launch_error else {
            return;
        };
        let width = (ctx.content_rect().width() - 64.0).clamp(260.0, 680.0);
        let log_height = (ctx.content_rect().height() - 170.0).clamp(80.0, 410.0);
        let modal = egui::Modal::new(egui::Id::new("modded_launch_error")).show(ctx, |ui| {
            ui.set_width(width);
            ui.heading(lang.text("Modded launch failed", "Игра с модами не запустилась"));
            ui.label(lang.text("Launch log", "Журнал запуска"));
            egui::ScrollArea::vertical()
                .max_height(log_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut log.as_str())
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(1),
                    );
                });
            ui.separator();
            let mut close = false;
            ui.horizontal_wrapped(|ui| {
                if ui.button(lang.text("Copy log", "Скопировать журнал")).clicked() {
                    ctx.copy_text(log.clone());
                }
                if ui.button(lang.text("Data & logs", "Данные и журналы")).clicked() {
                    actions.push(UiAction::OpenLogs);
                }
                if ui.button(lang.text("Close", "Закрыть")).clicked() {
                    close = true;
                }
            });
            close
        });
        if modal.inner || modal.should_close() {
            self.modded_launch_error = None;
        }
    }

    fn remove_dialog(
        &mut self,
        ctx: &egui::Context,
        data: &UiData<'_>,
        actions: &mut Vec<UiAction>,
    ) {
        let Some(name) = self.remove.clone() else {
            return;
        };
        let lang = data.language;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("remove_modal")).show(ctx, |ui| {
            ui.set_width(410.0);
            ui.heading(lang.text("Remove this mod?", "Удалить этот мод?"));
            ui.label(&name);
            ui.label(lang.text("Its configuration files will be kept. A package needed by another installed mod cannot be removed.", "Файлы настроек сохранятся. Пакет, необходимый другому установленному моду, удалить нельзя."));
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!data.busy, egui::Button::new(lang.text("Uninstall", "Удалить"))).clicked() { actions.push(UiAction::Remove { package: name.clone() }); close = true; }
                if ui.button(lang.text("Cancel", "Отмена")).clicked() { close = true; }
            });
        });
        if close || modal.should_close() {
            self.remove = None;
        }
    }
}

enum NavigationIcon {
    Folder,
    Globe,
    Gear,
}

fn dependency_card<'a>(
    ui: &mut egui::Ui,
    lang: Language,
    dependency: &str,
    catalog: &'a [Package],
    actions: &mut Vec<UiAction>,
    _preview_first: bool,
) -> Option<&'a Package> {
    let (full_name, required_version) = dependency.rsplit_once('-').unwrap_or((dependency, ""));
    let package = catalog
        .iter()
        .find(|package| package.full_name == full_name);
    let version = package.and_then(|package| {
        package
            .version(required_version)
            .or_else(|| package.latest())
    });
    let (fallback_owner, fallback_name) = full_name.split_once('-').unwrap_or(("", full_name));
    let name = package.map(|p| p.name.as_str()).unwrap_or(fallback_name);
    let owner = package.map(|p| p.owner.as_str()).unwrap_or(fallback_owner);
    let icon = version.map(|v| v.icon.as_str()).unwrap_or("");
    let id = ui.make_persistent_id(("dependency_card", dependency));
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    #[cfg(debug_assertions)]
    if _preview_first && std::env::var("R2MML_PREVIEW_EXPAND_DEPENDENCIES").as_deref() == Ok("1") {
        state.set_open(true);
    }
    let mut open_package = false;
    egui::Frame::group(ui.style())
        .corner_radius(10)
        .inner_margin(10)
        .show(ui, |ui| {
            let header = ui.horizontal(|ui| {
                mod_icon(ui, icon, name, 38.0);
                let text_width = (ui.available_width() - 24.0).max(60.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(text_width, 38.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(text_width);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.add(
                            egui::Label::new(
                                RichText::new(name.replace('_', " ")).strong().size(13.0),
                            )
                            .truncate(),
                        )
                        .on_hover_text(name);
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{} {owner}", lang.text("by", "Автор:")))
                                    .small()
                                    .weak(),
                            )
                            .truncate(),
                        );
                    },
                );
                let (arrow, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                let center = arrow.center();
                let points = if state.is_open() {
                    vec![
                        center + Vec2::new(-4.0, -2.0),
                        center + Vec2::new(4.0, -2.0),
                        center + Vec2::new(0.0, 3.0),
                    ]
                } else {
                    vec![
                        center + Vec2::new(-2.0, -4.0),
                        center + Vec2::new(-2.0, 4.0),
                        center + Vec2::new(3.0, 0.0),
                    ]
                };
                ui.painter().add(egui::Shape::convex_polygon(
                    points,
                    ui.visuals().weak_text_color(),
                    Stroke::NONE,
                ));
            });
            if ui
                .interact(
                    header.response.rect,
                    id.with("header"),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                state.toggle(ui);
            }
            state.show_body_unindented(ui, |ui| {
                ui.add_space(8.0);
                ui.separator();
                if let Some(version) = version {
                    ui.label(RichText::new(&version.description).size(12.0));
                }
                ui.label(
                    RichText::new(format!(
                        "{} {required_version}",
                        lang.text("Required version:", "Нужная версия:")
                    ))
                    .small()
                    .weak(),
                );
                if let Some(package) = package {
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            lang.text("Updated:", "Обновлён:"),
                            package.date_updated.split('T').next().unwrap_or("")
                        ))
                        .small()
                        .weak(),
                    );
                    if !package.categories.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "{} {}",
                                lang.text("Categories:", "Категории:"),
                                package.categories.join(", ")
                            ))
                            .small()
                            .weak(),
                        );
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} {}",
                                compact_count(package.total_downloads()),
                                lang.text("downloads", "скачиваний")
                            ))
                            .small(),
                        );
                        ui.label(
                            RichText::new(format!(
                                "· {} {}",
                                package.rating_score.max(0),
                                lang.text("likes", "оценок")
                            ))
                            .small(),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        if let Some(version) = version {
                            if !version.website_url.is_empty()
                                && ui.link(lang.text("Website", "Сайт мода")).clicked()
                            {
                                actions.push(UiAction::OpenUrl(version.website_url.clone()));
                            }
                        }
                        if !package.package_url.is_empty() && ui.link("Thunderstore").clicked() {
                            actions.push(UiAction::OpenUrl(package.package_url.clone()));
                        }
                        if ui.button(lang.text("Open mod", "Открыть мод")).clicked() {
                            open_package = true;
                        }
                    });
                } else {
                    ui.label(
                        RichText::new(lang.text(
                            "Refresh Catalog to load package details.",
                            "Обновите раздел «Каталог», чтобы загрузить сведения о пакете.",
                        ))
                        .small()
                        .weak(),
                    );
                }
            });
        });
    if open_package { package } else { None }
}

fn navigation(
    ui: &mut egui::Ui,
    icon: NavigationIcon,
    name: &str,
    count: Option<usize>,
    selected: bool,
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            selected,
            count
                .map(|value| format!("{name}, {value}"))
                .unwrap_or_else(|| name.to_owned()),
        )
    });
    let background = if selected {
        BLUE.gamma_multiply(if ui.visuals().dark_mode { 0.30 } else { 0.14 })
    } else if response.hovered() {
        ui.visuals().widgets.hovered.bg_fill
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 8.0, background);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            8.0,
            Stroke::new(1.0_f32, BLUE),
            egui::StrokeKind::Inside,
        );
    }
    navigation_icon(
        ui.painter(),
        egui::pos2(rect.left() + 20.0, rect.center().y),
        icon,
        if selected {
            ui.visuals().text_color()
        } else {
            ui.visuals().weak_text_color()
        },
    );
    let mut label_right = rect.right() - 12.0;
    if let Some(count) = count {
        let color = if selected {
            Color32::from_rgb(23, 48, 77)
        } else {
            Color32::WHITE
        };
        let galley =
            ui.painter()
                .layout_no_wrap(count.to_string(), FontId::proportional(11.0), color);
        let badge_width = (galley.size().x + 14.0).max(22.0);
        let badge = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 12.0 - badge_width / 2.0, rect.center().y),
            Vec2::new(badge_width, 22.0),
        );
        ui.painter().rect_filled(
            badge,
            5.0,
            if selected {
                Color32::from_rgb(232, 241, 255)
            } else {
                BLUE
            },
        );
        ui.painter()
            .galley(badge.center() - galley.size() / 2.0, galley, color);
        label_right = badge.left() - 10.0;
    }
    let label_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 36.0, rect.top()),
        egui::pos2(label_right, rect.bottom()),
    );
    ui.painter().with_clip_rect(label_rect).text(
        egui::pos2(label_rect.left(), label_rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        FontId::proportional(13.0),
        ui.visuals().text_color(),
    );
    response.clicked()
}

fn navigation_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    icon: NavigationIcon,
    color: Color32,
) {
    let stroke = Stroke::new(1.3_f32, color);
    match icon {
        NavigationIcon::Folder => {
            let points = [
                (-7.0, -5.0),
                (-2.0, -5.0),
                (0.0, -2.5),
                (7.0, -2.5),
                (7.0, 5.5),
                (-7.0, 5.5),
            ]
            .into_iter()
            .map(|(x, y)| center + Vec2::new(x, y))
            .collect();
            painter.add(egui::Shape::closed_line(points, stroke));
            painter.line_segment(
                [
                    center + Vec2::new(-7.0, -1.5),
                    center + Vec2::new(7.0, -1.5),
                ],
                stroke,
            );
        }
        NavigationIcon::Globe => {
            painter.circle_stroke(center, 7.0, stroke);
            painter.line_segment(
                [center + Vec2::new(-7.0, 0.0), center + Vec2::new(7.0, 0.0)],
                stroke,
            );
            let meridian = (0..32)
                .map(|index| {
                    let angle = index as f32 * std::f32::consts::TAU / 32.0;
                    center + Vec2::new(angle.cos() * 3.0, angle.sin() * 7.0)
                })
                .collect();
            painter.add(egui::Shape::closed_line(meridian, stroke));
        }
        NavigationIcon::Gear => {
            let outline = (0..32)
                .map(|index| {
                    let angle = index as f32 * std::f32::consts::TAU / 32.0;
                    let radius = if matches!(index % 4, 1 | 2) { 7.0 } else { 5.5 };
                    center + Vec2::new(angle.cos() * radius, angle.sin() * radius)
                })
                .collect();
            painter.add(egui::Shape::closed_line(outline, stroke));
            painter.circle_stroke(center, 2.4, stroke);
        }
    }
}

fn logo(ui: &mut egui::Ui, size: f32) {
    ui.add(
        egui::Image::new(egui::include_image!("../assets/r2mml-icon.png"))
            .fit_to_exact_size(Vec2::splat(size)),
    );
}

fn mod_icon(ui: &mut egui::Ui, url: &str, name: &str, size: f32) {
    if url.starts_with("https://") {
        ui.add(
            egui::Image::new(url)
                .fit_to_exact_size(Vec2::splat(size))
                .corner_radius(9),
        );
    } else {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 9.0, BLUE.gamma_multiply(0.18));
        let initials: String = name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(2)
            .collect();
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            initials,
            FontId::proportional(size * 0.32),
            BLUE,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn package_row(
    ui: &mut egui::Ui,
    id: &str,
    name: &str,
    owner: &str,
    version: &str,
    icon: &str,
    description: &str,
    selected: bool,
    badge: Option<&str>,
    enabled: Option<bool>,
    can_update: bool,
    busy: bool,
    lang: Language,
) -> (bool, Option<bool>, bool) {
    let mut toggle = None;
    let mut update_clicked = false;
    let mut accessory_left = None;
    let selected_fill = BLUE.gamma_multiply(if ui.visuals().dark_mode { 0.19 } else { 0.10 });
    let normal_fill = if ui.visuals().dark_mode {
        Color32::from_rgb(29, 31, 37)
    } else {
        Color32::WHITE
    };
    let response = ui
        .push_id(id, |ui| {
            let frame = egui::Frame::new()
                .fill(if selected { selected_fill } else { normal_fill })
                .corner_radius(12)
                .inner_margin(12)
                .stroke(Stroke::new(
                    1.0_f32,
                    if selected {
                        BLUE.gamma_multiply(0.45)
                    } else {
                        ui.visuals()
                            .widgets
                            .noninteractive
                            .bg_stroke
                            .color
                            .gamma_multiply(0.35)
                    },
                ))
                .show(ui, |ui| {
                    ui.set_min_width((ui.available_width() - 2.0).max(100.0));
                    ui.horizontal(|ui| {
                        mod_icon(ui, icon, name, 44.0);
                        let spacing = ui.spacing().item_spacing.x;
                        let reserved = if enabled.is_some() { 34.0 + spacing } else { 0.0 }
                            + if can_update { 30.0 + spacing } else { 0.0 };
                        let text_width = (ui.available_width() - reserved).max(0.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(text_width, 44.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                // Reserve the whole text column even for short titles so every
                                // switch stays at the same trailing edge of its card.
                                ui.set_width(text_width);
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.add(
                                    egui::Label::new(RichText::new(name.replace('_', " ")).strong())
                                        .truncate(),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!(
                                            "{owner}  ·  {version}{}",
                                            badge.map(|s| format!("  ·  {s}")).unwrap_or_default()
                                        ))
                                        .size(11.0)
                                        .weak(),
                                    )
                                    .truncate(),
                                );
                                if !description.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(description).size(11.0).weak(),
                                        )
                                        .truncate(),
                                    );
                                }
                            },
                        );
                        if can_update {
                            ui.add_enabled_ui(!busy, |ui| {
                                let response = mod_update_button(ui, lang);
                                accessory_left = Some(response.rect.left());
                                update_clicked = response.clicked();
                            });
                        }
                        if let Some(value) = enabled {
                            ui.add_enabled_ui(!busy, |ui| {
                                let response = toggle_switch(ui, value, lang);
                                accessory_left.get_or_insert(response.rect.left());
                                if response.clicked() {
                                    toggle = Some(!value);
                                }
                            });
                        }
                    });
                });
            // A click response over the entire frame would cover the trailing
            // controls, including when they are disabled during a task.
            let mut selection_rect = frame.response.rect;
            if let Some(left) = accessory_left {
                selection_rect.max.x = left - 2.0;
            }
            ui.interact(
                selection_rect,
                frame.response.id.with("select"),
                egui::Sense::click(),
            )
        })
        .inner;
    (response.clicked(), toggle, update_clicked)
}

fn cloud_update_icon(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let pos = |x, y| center + Vec2::new(x, y);
    let stroke = Stroke::new(1.4_f32, color);
    for curve in [
        [pos(-4.3, 3.3), pos(-8.0, 3.3), pos(-9.0, -2.0), pos(-4.8, -2.8)],
        [pos(-4.8, -2.8), pos(-4.4, -7.5), pos(3.0, -8.0), pos(4.0, -3.1)],
        [pos(4.0, -3.1), pos(8.7, -4.4), pos(9.8, 3.3), pos(4.2, 3.3)],
    ] {
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            curve, false, Color32::TRANSPARENT, stroke,
        ));
    }
    painter.line_segment([pos(0.0, -2.0), pos(0.0, 6.0)], stroke);
    painter.add(egui::Shape::line(vec![pos(-2.8, 3.2), pos(0.0, 6.0), pos(2.8, 3.2)], stroke));
}

fn mod_update_button(ui: &mut egui::Ui, lang: Language) -> egui::Response {
    let label = lang.text("An update is available", "Доступно обновление");
    let (rect, response) = ui.allocate_exact_size(Vec2::new(30.0, 22.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
    if response.hovered() {
        ui.painter().rect_filled(rect, 5.0, ui.visuals().widgets.hovered.bg_fill);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0_f32, BLUE), egui::StrokeKind::Inside);
    }
    cloud_update_icon(ui.painter(), rect.center(), if ui.is_enabled() {
        BLUE
    } else {
        ui.visuals().weak_text_color()
    });
    response.on_hover_text(label)
}

fn toggle_switch(ui: &mut egui::Ui, enabled: bool, lang: Language) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(34.0, 22.0), egui::Sense::click());
    let fill = if enabled { BLUE } else { ui.visuals().widgets.inactive.bg_fill };
    ui.painter().rect_filled(rect, 11.0, fill);
    ui.painter().circle_filled(
        egui::pos2(rect.center().x + if enabled { 6.0 } else { -6.0 }, rect.center().y),
        8.0,
        Color32::WHITE,
    );
    response.on_hover_text(if enabled {
        lang.text("Disable", "Отключить")
    } else {
        lang.text("Enable", "Включить")
    })
}

fn empty(ui: &mut egui::Ui, _lang: Language, title: &str, description: &str) {
    ui.add_space(55.0);
    ui.label(RichText::new(title).size(23.0).strong());
    ui.add_space(8.0);
    ui.label(RichText::new(description).weak());
    ui.add_space(16.0);
}

fn compact_description(ui: &mut egui::Ui, description: &str) {
    if description.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::simple(
        description.to_owned(),
        FontId::proportional(12.0),
        ui.visuals().text_color(),
        ui.available_width(),
    );
    job.wrap.max_rows = 3;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let truncated = galley.elided;
    let response = ui.add(egui::Label::new(galley));
    if truncated {
        response.on_hover_text(description);
    }
}

fn compact_count(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

fn size_label(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else {
        format!("{:.0} KB", bytes as f64 / 1_024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disable_frame(
        state: &mut UiState,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        lang: Language,
        busy: bool,
    ) -> (Vec<UiAction>, egui::FullOutput) {
        let mut actions = Vec::new();
        let output = ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(940.0, 620.0))),
            events,
            ..Default::default()
        }, |ctx| {
            state.configure(ctx);
            egui::CentralPanel::default().show(ctx, |_| {});
            state.disable_dialog(ctx, &UiData {
                language: lang, catalog: &[], installed: &[], mod_updates: &[], game_path: "", status: "",
                busy, progress: None, error: None, readme: None, changelog: None,
                check_updates: true, available_update: None, update_download: None,
            }, &mut actions);
        });
        (actions, output)
    }

    fn modal_button(output: &egui::FullOutput, label: &str) -> egui::Rect {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        }).unwrap_or_else(|| panic!("button label missing: {label}"))
    }

    #[test]
    fn update_versions_have_visible_glyphs_in_both_languages() {
        let prefix = concat!("R2MML ", env!("CARGO_PKG_VERSION"), " ");
        for language in [Language::En, Language::Ru] {
            let ctx = egui::Context::default();
            let mut state = UiState::default();
            let mut frame = || {
                ctx.run(egui::RawInput::default(), |ctx| {
                    state.configure(ctx);
                    state.update_dialog(
                        ctx,
                        &UiData {
                            language,
                            catalog: &[],
                            installed: &[],
                            mod_updates: &[],
                            game_path: "",
                            status: "",
                            busy: false,
                            progress: None,
                            error: None,
                            readme: None,
                            changelog: None,
                            check_updates: true,
                            available_update: Some("1.2.3"),
                            update_download: None,
                        },
                        &mut Vec::new(),
                    );
                })
            };
            frame();
            let output = frame();
            let versions = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text().starts_with(prefix) => {
                        Some(&text.galley)
                    }
                    _ => None,
                })
                .expect("the update dialog shows the current and available versions");
            assert!(versions.text().ends_with("1.2.3"));
            let font = &versions.job.sections[0].format.font_id;
            assert!(
                ctx.fonts_mut(|fonts| fonts.has_glyphs(font, versions.text())),
                "Missing glyph in {:?}",
                versions.text()
            );
        }
    }

    #[test]
    fn modded_launch_failure_displays_and_copies_the_log() {
        let ctx = egui::Context::default();
        let mut state = UiState::default();
        let log = "Doorstop failed to load\nBepInEx did not start";
        state.show_modded_launch_error(log.to_owned());
        let frame = |state: &mut UiState, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(940.0, 620.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    state.configure(ctx);
                    egui::CentralPanel::default().show(ctx, |_| {});
                    state.modded_launch_error_dialog(ctx, Language::En, &mut Vec::new());
                },
            )
        };
        for _ in 0..3 {
            frame(&mut state, vec![]);
        }
        let output = frame(&mut state, vec![]);
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == log)
        }));
        let pos = modal_button(&output, "Copy log").center();
        frame(&mut state, vec![egui::Event::PointerMoved(pos)]);
        let pointer = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut state, vec![pointer(true)]);
        let output = frame(&mut state, vec![pointer(false)]);
        assert!(output.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(copied) if copied == log)
        }));
        assert!(state.modded_launch_error.is_some());
        frame(
            &mut state,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(state.modded_launch_error.is_none());
    }

    fn modal_click(label: &str, lang: Language, busy: bool) -> (Vec<UiAction>, bool) {
        let ctx = egui::Context::default();
        let mut state = UiState::default();
        state.confirm_disable("Owner-Library".into(), (0..60).map(|n| format!("Owner-Mod{n}")).collect());
        disable_frame(&mut state, &ctx, vec![], lang, busy);
        disable_frame(&mut state, &ctx, vec![], lang, busy);
        disable_frame(&mut state, &ctx, vec![], lang, busy);
        let (_, output) = disable_frame(&mut state, &ctx, vec![], lang, busy);
        let buttons = [
            modal_button(&output, lang.text("Disable all", "Отключить все")),
            modal_button(&output, lang.text("Disable only this mod", "Отключить только этот мод")),
            modal_button(&output, lang.text("Cancel", "Отмена")),
        ];
        for button in buttons {
            assert!((button.center().y - buttons[0].center().y).abs() < 0.5, "all modal buttons must share one row");
            assert!(button.min.x >= 0.0 && button.max.x <= 940.0 && button.min.y >= 0.0 && button.max.y <= 620.0,
                "modal actions must fit the smallest window: {button:?}");
        }
        let rect = modal_button(&output, label);
        assert!(rect.min.y >= 0.0 && rect.max.y <= 620.0, "modal actions must fit the smallest window: {rect:?}");
        let pos = rect.center();
        disable_frame(&mut state, &ctx, vec![egui::Event::PointerMoved(pos)], lang, busy);
        disable_frame(&mut state, &ctx, vec![egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE,
        }], lang, busy);
        let (actions, _) = disable_frame(&mut state, &ctx, vec![egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE,
        }], lang, busy);
        (actions, state.disable.is_some())
    }

    #[test]
    fn dependency_dialog_choices_and_cancel_are_distinct() {
        for lang in [Language::En, Language::Ru] {
            let (all, open) = modal_click(lang.text("Disable all", "Отключить все"), lang, false);
            assert!(!open);
            assert!(matches!(&all[..], [UiAction::Disable { package, mode: crate::install::DisableMode::AllDependents }] if package == "Owner-Library"));
            let (only, open) = modal_click(lang.text("Disable only this mod", "Отключить только этот мод"), lang, false);
            assert!(!open);
            assert!(matches!(&only[..], [UiAction::Disable { package, mode: crate::install::DisableMode::OnlySelected }] if package == "Owner-Library"));
            let (cancel, open) = modal_click(lang.text("Cancel", "Отмена"), lang, false);
            assert!(cancel.is_empty() && !open);
        }
    }

    #[test]
    fn dependency_dialog_busy_and_escape_never_emit_disable() {
        let (actions, open) = modal_click("Disable all", Language::En, true);
        assert!(actions.is_empty() && open);
        let ctx = egui::Context::default();
        let mut state = UiState::default();
        state.confirm_disable("Owner-Library".into(), vec!["Owner-Dependent".into()]);
        disable_frame(&mut state, &ctx, vec![], Language::En, false);
        let (actions, _) = disable_frame(&mut state, &ctx, vec![egui::Event::Key {
            key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false,
            modifiers: egui::Modifiers::NONE,
        }], Language::En, false);
        assert!(actions.is_empty() && state.disable.is_none());
    }

    fn row_frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        enabled: bool,
        busy: bool,
    ) -> ((bool, Option<bool>, bool), egui::FullOutput) {
        let mut action = (false, None, false);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(600.0, 200.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    action = package_row(
                        ui, "example", "Example", "Author", "1.0.0", "", "Description",
                        false, None, Some(enabled), true, busy, Language::En,
                    );
                });
            },
        );
        (action, output)
    }

    fn row_click(enabled: bool, busy: bool, control: &str) -> (bool, Option<bool>, bool) {
        let ctx = egui::Context::default();
        row_frame(&ctx, vec![], enabled, busy);
        let (_, output) = row_frame(&ctx, vec![], enabled, busy);
        let switch_rect = output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.rect.size() == Vec2::new(34.0, 22.0) => Some(rect.rect),
            _ => None,
        }).expect("the row renders a switch");
        let pos = match control {
            "switch" => switch_rect.center(),
            "update" => egui::pos2(switch_rect.left() - ctx.style().spacing.item_spacing.x - 15.0, switch_rect.center().y),
            _ => egui::pos2(100.0, switch_rect.center().y),
        };
        row_frame(&ctx, vec![egui::Event::PointerMoved(pos)], enabled, busy);
        row_frame(&ctx, vec![egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: true,
            modifiers: egui::Modifiers::NONE,
        }], enabled, busy);
        row_frame(&ctx, vec![egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: false,
            modifiers: egui::Modifiers::NONE,
        }], enabled, busy).0
    }

    #[test]
    fn installed_switch_click_changes_enabled_state_without_selecting_row() {
        assert_eq!(row_click(true, false, "switch"), (false, Some(false), false));
        assert_eq!(row_click(false, false, "switch"), (false, Some(true), false));
    }

    #[test]
    fn installed_row_click_still_selects_without_toggling() {
        assert_eq!(row_click(true, false, "row"), (true, None, false));
    }

    #[test]
    fn busy_switch_does_not_toggle_or_select_row() {
        assert_eq!(row_click(true, true, "switch"), (false, None, false));
    }

    #[test]
    fn clicking_the_update_icon_does_not_select_the_row_or_toggle_the_mod() {
        assert_eq!(row_click(true, false, "update"), (false, None, true));
        assert_eq!(row_click(true, true, "update"), (false, None, false));
    }

    #[test]
    fn mod_update_dialogs_require_confirmation_and_cancel_without_an_action() {
        let mut state = UiState::default();
        let catalog = [Package {
            name: "Example".into(), full_name: "Author-Example".into(), owner: "Author".into(),
            versions: vec![crate::catalog::PackageVersion {
                version_number: "2.0.0".into(), is_active: true, ..Default::default()
            }],
            ..Default::default()
        }];
        let updates: Vec<_> = (0..35).map(|index| ModUpdate {
            full_name: if index == 0 { "Author-Example".into() } else { format!("Author-Example_{index}") },
            name: format!("Example {index}"),
            installed_version: "1.0.0".into(), latest_version: "2.0.0".into(),
            versions: vec!["2.0.0".into()],
        }).collect();
        for language in [Language::En, Language::Ru] {
            for bulk in [false, true] {
                for confirm in [false, true] {
                    let ctx = egui::Context::default();
                    state.confirm_mod_updates = bulk;
                    state.download = if bulk { None } else {
                        Some(VersionDialog { package: "Author-Example".into(), version: "2.0.0".into(), updating: true })
                    };
                    let mut frame = |events| {
                        let data = UiData {
                            language, catalog: &catalog, installed: &[], mod_updates: &updates,
                            game_path: "", status: "", busy: false, progress: None, error: None,
                            readme: None, changelog: None, check_updates: true, available_update: None,
                            update_download: None,
                        };
                        let mut actions = Vec::new();
                        let output = ctx.run(egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(940.0, 620.0))),
                            events, ..Default::default()
                        }, |ctx| {
                            state.configure(ctx);
                            egui::CentralPanel::default().show(ctx, |_| {});
                            if bulk {
                                state.mod_updates_dialog(ctx, &data, &mut actions);
                            } else {
                                state.download_dialog(ctx, &data, &mut actions);
                            }
                        });
                        (actions, output)
                    };
                    assert!(frame(vec![]).0.is_empty());
                    let (_, output) = frame(vec![]);
                    let label = if !confirm {
                        language.text("Cancel", "Отмена")
                    } else if bulk {
                        language.text("Update all", "Обновить все")
                    } else {
                        language.text("Update with dependencies", "Обновить с зависимостями")
                    };
                    let button = modal_button(&output, label);
                    assert!(button.max.y <= 620.0);
                    let pos = button.center();
                    frame(vec![egui::Event::PointerMoved(pos)]);
                    let click = |pressed| egui::Event::PointerButton {
                        pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                    };
                    frame(vec![click(true)]);
                    let (actions, _) = frame(vec![click(false)]);
                    match (confirm, bulk, actions.as_slice()) {
                        (false, _, []) | (true, true, [UiAction::UpdateAll]) => {},
                        (true, false, [UiAction::UpdateMod { package, version }]) => {
                            assert_eq!((package.as_str(), version.as_str()), ("Author-Example", "2.0.0"));
                        }
                        _ => panic!("Unexpected update action: {actions:?}"),
                    }
                    assert!(!state.confirm_mod_updates && state.download.is_none());
                }
            }
        }
    }
}

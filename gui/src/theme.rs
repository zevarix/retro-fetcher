//! Shared native colors and one installation's light/dark preference.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, px, rgb};

/// The explicit app choice is independent of source settings and portable plans.
pub(crate) struct Preference {
    mode: ThemeMode,
    path: Option<PathBuf>,
    notice: Option<String>,
}

impl Preference {
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self {
            mode: ThemeMode::Light,
            path: None,
            notice: None,
        }
    }

    pub(crate) fn load() -> Self {
        let path = local_path();
        let result = path.as_deref().map_or(Ok(ThemeMode::Light), read);
        let (mode, notice) = match result {
            Ok(mode) => (mode, None),
            Err(error) => (
                ThemeMode::Light,
                Some(format!(
                    "Could not read theme preference. Using light. {error}"
                )),
            ),
        };
        Self { mode, path, notice }
    }

    pub(crate) fn mode(&self) -> ThemeMode {
        self.mode
    }

    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub(crate) fn toggle(&mut self) {
        self.mode = if self.mode.is_dark() {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        self.notice = match self.path.as_deref() {
            Some(path) => save(path, self.mode)
                .err()
                .map(|error| format!("Theme changed for this session. Could not save it. {error}")),
            None => Some(
                "Theme changed for this session. No local settings folder is available.".into(),
            ),
        };
    }
}

fn local_path() -> Option<PathBuf> {
    if let Some(path) =
        std::env::var_os("RETRO_FETCHER_THEME_PREFERENCE").filter(|path| !path.is_empty())
    {
        return Some(PathBuf::from(path));
    }
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(|folder| PathBuf::from(folder).join("Retro Fetcher").join("theme"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|folder| folder.join("retro-fetcher").join("theme"))
    }
}

fn read(path: &Path) -> io::Result<ThemeMode> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ThemeMode::Light),
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.file_type().is_file() => {
            return Err(io::Error::other(
                "The theme preference is not a regular file.",
            ));
        }
        Ok(_) => {}
    }
    let mut value = String::new();
    // A preference is only one word. Bound malformed local input as well.
    File::open(path)?.take(16).read_to_string(&mut value)?;
    match value.as_str() {
        "light" | "light\n" => Ok(ThemeMode::Light),
        "dark" | "dark\n" => Ok(ThemeMode::Dark),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a light or dark theme preference.",
        )),
    }
}

fn save(path: &Path, mode: ThemeMode) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_file() => {
            return Err(io::Error::other(
                "The theme preference is not a regular file.",
            ));
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(if mode.is_dark() {
        b"dark\n"
    } else {
        b"light\n"
    })?;
    // A failed write leaves the previous choice intact. The rename replaces the
    // preference itself instead of truncating a redirected target.
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Apply the reference palette through Kit's update API so its component tokens,
/// Base scrollbars and every open native surface receive the same colors.
pub(crate) fn apply(mode: ThemeMode, cx: &mut App) {
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        let dark = mode.is_dark();
        let color = |light, dark_color| rgb(if dark { dark_color } else { light }).into();
        let ground = color(0xe9e9e5, 0x1c1c1f);
        let card = color(0xfdfdfb, 0x242428);
        let panel = color(0xf2f2ed, 0x2b2b30);
        let ink = color(0x232327, 0xecece8);
        let secondary_ink = color(0x55554f, 0xc4c4bd);
        let line = color(0xd3d3cb, 0x3a3a40);
        let strong_line = color(0xbcbcb2, 0x4a4a52);
        // In dark mode Kit also blends the input border into the field itself.
        let control_edge = color(0x74746e, 0xa2a2aa);
        let action = color(0x2467ad, 0x76b5f3);
        let action_hover = color(0x19558f, 0x9bcaff);
        let action_soft = color(0xe4eef8, 0x20354a);
        let red = color(0xbc2322, 0xff7b72);
        let red_hover = color(0xa61b1b, 0xff9a92);
        let red_soft = color(0xfbeae9, 0x3d2322);
        let button_red = color(0xdd2b2a, 0xd63a38);
        let button_red_hover = rgb(0xbc2322).into();
        let green = color(0x1b7736, 0x4caf6a);
        let green_pressed = color(0x155c2a, 0x439c5d);
        let amber = color(0x8a5f00, 0xd2a24a);
        let white = rgb(0xfdfdfb).into();

        theme.background = ground;
        theme.foreground = ink;
        theme.border = line;
        theme.input = control_edge;
        theme.caret = ink;
        theme.accent = panel;
        theme.accent_foreground = ink;
        theme.muted = panel;
        theme.muted_foreground = secondary_ink;
        theme.popover = card;
        theme.popover_foreground = ink;
        theme.group_box = card;
        theme.group_box_foreground = ink;
        theme.accordion = card;
        theme.description_list_label = panel;
        theme.description_list_label_foreground = secondary_ink;

        theme.button = card;
        theme.button_foreground = ink;
        theme.button_hover = panel;
        theme.button_active = ground;
        // Keep the same opaque, contrasting pair for primary controls and buttons.
        theme.primary = action;
        theme.primary_foreground = if dark { ground } else { white };
        theme.primary_hover = action_hover;
        theme.primary_active = action_hover;
        theme.button_primary = action;
        theme.button_primary_foreground = theme.primary_foreground;
        theme.button_primary_hover = action_hover;
        theme.button_primary_active = action_hover;
        theme.info = action;
        theme.info_foreground = theme.primary_foreground;
        theme.info_hover = action_hover;
        theme.info_active = action_hover;
        theme.secondary = panel;
        theme.secondary_foreground = ink;
        theme.secondary_hover = ground;
        theme.secondary_active = strong_line;
        theme.button_secondary = panel;
        theme.button_secondary_foreground = ink;
        theme.button_secondary_hover = ground;
        theme.button_secondary_active = strong_line;
        theme.danger = red;
        theme.danger_foreground = if dark { ground } else { white };
        theme.danger_hover = red_hover;
        theme.danger_active = red_hover;
        theme.button_danger = button_red;
        theme.button_danger_foreground = white;
        theme.button_danger_hover = button_red_hover;
        theme.button_danger_active = button_red_hover;
        theme.success = green;
        theme.success_foreground = if dark { ground } else { white };
        theme.success_hover = green_pressed;
        theme.success_active = green_pressed;
        theme.button_success = green;
        theme.button_success_foreground = theme.success_foreground;
        theme.button_success_hover = green_pressed;
        theme.button_success_active = green_pressed;
        theme.warning = amber;
        theme.warning_foreground = if dark { ground } else { white };
        theme.warning_hover = amber;
        theme.warning_active = amber;
        theme.button_warning = amber;
        theme.button_warning_foreground = theme.warning_foreground;
        theme.button_warning_hover = amber;
        theme.button_warning_active = amber;
        theme.link = action;
        theme.link_hover = action_hover;
        theme.link_active = action_hover;
        // Kit draws the outside focus band at half opacity.
        theme.ring = color(0x001339, 0xd7efff);
        theme.focus_ring = true;
        theme.selection = action_soft;
        theme.drag_border = action;
        theme.drop_target = action_soft;
        theme.progress_bar = action;
        theme.slider_bar = action;
        theme.slider_thumb = card;
        theme.switch = control_edge;
        theme.switch_thumb = card;
        theme.skeleton = line;

        theme.colors.list = card;
        theme.list_even = panel;
        theme.list_head = panel;
        theme.list_hover = panel;
        theme.list_active = action_soft;
        theme.list_active_border = action;
        theme.list_highlight_foreground = theme.link;
        theme.table = card;
        theme.table_even = card;
        theme.table_head = panel;
        theme.table_head_foreground = secondary_ink;
        theme.table_foot = panel;
        theme.table_foot_foreground = secondary_ink;
        theme.table_hover = panel;
        theme.table_active = action_soft;
        theme.table_active_border = action;
        theme.table_row_border = line;
        theme.tab = panel;
        theme.tab_foreground = secondary_ink;
        theme.tab_active = card;
        theme.tab_active_foreground = ink;
        theme.tab_bar = ground;
        theme.tab_bar_segmented = panel;
        theme.title_bar = panel;
        theme.title_bar_border = strong_line;
        theme.status_bar = panel;
        theme.status_bar_border = strong_line;
        theme.window_border = strong_line;

        theme.sidebar = color(0x232327, 0x17171a);
        theme.sidebar_foreground = color(0xb3b3ab, 0x9a9a92);
        theme.sidebar_accent = color(0x33333a, 0x2a2a30);
        theme.sidebar_accent_foreground = white;
        theme.sidebar_border = rgb(0x3a3a41).into();
        theme.sidebar_primary = rgb(0x76b5f3).into();
        theme.sidebar_primary_foreground = theme.sidebar;
        theme.scrollbar = ground;
        theme.scrollbar_thumb = control_edge;
        theme.scrollbar_thumb_hover = secondary_ink;
        theme.chart_1 = action;
        theme.chart_2 = green;
        theme.chart_3 = amber;
        theme.chart_grid = line;
        theme.chart_bullish = green;
        theme.chart_bearish = red;
        theme.red = red;
        theme.red_light = red_soft;
        theme.green = green;
        theme.green_light = color(0xe3f0e6, 0x1e3324);
        theme.yellow = amber;
        theme.yellow_light = color(0xf8edd3, 0x3a2f14);
        theme.radius = px(7.);
        theme.radius_lg = px(10.);
    });
}

#[cfg(test)]
mod tests {
    use super::{Preference, read, save};
    use gpui_kit::component::ThemeMode;
    use std::fs;
    use std::io;

    #[test]
    fn saved_theme_survives_reopening_and_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings").join("theme");
        assert_eq!(read(&path).unwrap(), ThemeMode::Light);
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            save(&path, mode).unwrap();
            assert_eq!(read(&path).unwrap(), mode);
        }
    }

    #[test]
    fn malformed_theme_is_reported_and_not_modified_by_reading() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("theme");
        for value in ["", "system", "dark\nextra", "dark             "] {
            fs::write(&path, value).unwrap();
            assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
            assert_eq!(fs::read_to_string(&path).unwrap(), value);
        }
    }

    #[test]
    fn save_failure_keeps_the_session_choice_and_reports_the_limit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("theme");
        fs::create_dir(&path).unwrap();
        let mut preference = Preference {
            mode: ThemeMode::Light,
            path: Some(path.clone()),
            notice: None,
        };
        preference.toggle();
        assert_eq!(preference.mode(), ThemeMode::Dark);
        assert!(preference.notice().unwrap().contains("Could not save"));
        assert!(path.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn linked_preferences_do_not_change_the_target() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target");
        let path = directory.path().join("theme");
        fs::write(&target, "light\n").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(read(&path).is_err());
        assert!(save(&path, ThemeMode::Dark).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "light\n");
    }
}

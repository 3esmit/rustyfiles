use super::FolderView;
use crate::fluent_menu::{self, Item, MenuIcon, MenuView};
use crate::settings::{Settings, ThemePref};
use crate::t;
use gpui_kit::{App, WeakEntity};
use gpui_kit::assets::IconName as L;
use rf_core::Location;
use rf_win::drives::DriveKind;
use std::path::{Path, PathBuf};

const ID: &str = "airdrop";

fn target<'a>(dir: &'a Path, items: &'a [PathBuf], background: bool) -> Option<(&'a Path, bool)> {
    match items {
        [] if background => Some((dir, false)),
        [file] if !background && file.parent() == Some(dir) => Some((file, true)),
        _ => None,
    }
}

fn available() -> Option<PathBuf> {
    let program = crate::addons::program(ID)?;
    rf_win::network::awdl::ready().then_some(program)
}

impl FolderView {
    pub(crate) fn offer_airdrop_addon(
        &self, dir: &Path, items: &[PathBuf], background: bool, menu: WeakEntity<MenuView>, cx: &mut App,
    ) {
        if !cx.global::<Settings>().airdrop_addon_enabled || self.picking {
            return;
        }
        if !matches!(self.location(), Location::Path(current) if current == dir)
            || dir.ancestors().any(crate::archive_view::may_be_archive_name)
        {
            return;
        }
        let Some((path, send)) = target(dir, items, background) else { return };
        let drives = &self.places.read(cx).drives;
        if !rf_win::diskusage::drive_letter(dir).is_some_and(|letter| drives.iter().any(|d|
            d.letter == letter && matches!(d.kind, DriveKind::Fixed | DriveKind::Removable | DriveKind::RamDisk)))
        {
            return;
        }
        if send {
            let acted = self.acted_on();
            let [index] = acted.as_slice() else { return };
            if self.entries.get(*index as usize).is_none_or(|entry|
                entry.is_dir() || entry.is_symlink() || entry.is_cloud_placeholder())
            {
                return;
            }
        }
        let path = path.to_path_buf();
        cx.spawn(async move |cx| {
            // Check local state only. Opening a menu must never start the helper or the radio.
            if cx.background_executor().spawn(async { available() }).await.is_none() {
                return;
            }
            cx.update(|cx| {
                let Some(menu) = menu.upgrade().filter(|m| fluent_menu::is_showing(m, cx)) else { return };
                if !cx.global::<Settings>().airdrop_addon_enabled {
                    return;
                }
                let (label, icon) = if send {
                    (t!("AirDrop ile gönder (deneysel)…"), L::Send)
                } else {
                    (t!("AirDrop ile al (deneysel)…"), L::Download)
                };
                menu.update(cx, |m, cx| {
                    m.append_row(Item::action(label, MenuIcon::Lucide(icon), move |window, cx| {
                        let owner = window.window_handle();
                        let settings = cx.global::<Settings>();
                        if !settings.airdrop_addon_enabled { return; }
                        let theme = match settings.theme {
                            ThemePref::System => "system", ThemePref::Light => "light",
                            ThemePref::Dark => "dark", ThemePref::Black => "black",
                        };
                        let lang = settings.language.code().to_owned();
                        let path = path.clone();
                        cx.spawn(async move |cx| {
                            // The interface or installed version may have changed since the menu was opened.
                            let result = cx.background_executor().spawn(async move {
                                let exe = available().ok_or_else(|| t!("AirDrop eklentisi ve etkin bir AWDL bağlantısı gerekir.").to_string())?;
                                std::process::Command::new(exe)
                                    .args(["--theme", theme, "--lang", &lang, if send { "--send" } else { "--receive" }])
                                    .arg(path)
                                    .spawn()
                                    .map_err(|e| e.to_string())
                            }).await;
                            if let Err(error) = result {
                                let _ = owner.update(cx, |_, window, cx| {
                                    crate::prompt::notice(t!("AirDrop eklentisi başlatılamadı."), error, window, cx);
                                });
                            }
                        }).detach();
                    }));
                    cx.notify();
                });
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_local_menu_target_gets_a_command() {
        let dir = Path::new(r"C:\Pictures");
        let file = dir.join("ação --receive.png");
        let elsewhere = PathBuf::from(r"D:\Other\image.png");
        assert_eq!(target(dir, &[], true), Some((dir, false)));
        assert_eq!(target(dir, std::slice::from_ref(&file), false), Some((file.as_path(), true)));
        assert_eq!(target(dir, &[], false), None);
        assert_eq!(target(dir, &[elsewhere], false), None);
        assert_eq!(target(dir, &[file.clone(), file], false), None);
    }
}

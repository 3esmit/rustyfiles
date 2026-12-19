//! One explicit AirDrop operation at a time. The folder menu never starts discovery on its own.

use super::FolderView;
use crate::fluent_menu::{Item, MenuIcon};
use crate::prompt::{self, Button, Kind};
use crate::t;
use futures::channel::oneshot;
use gpui_kit::assets::IconName as L;
use gpui_kit::{App, Global, Window};
use rf_core::{Entry, Location};
use rf_win::drives::DriveKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) struct Progress(pub &'static str);
impl Global for Progress {}

fn local_folder(dir: &Path, kind: impl FnOnce(char) -> Option<DriveKind>) -> bool {
    dir.is_absolute() && rf_win::diskusage::drive_letter(dir).is_some_and(|letter| {
        matches!(kind(letter), Some(DriveKind::Fixed | DriveKind::Removable | DriveKind::RamDisk))
    }) && !dir.ancestors().any(crate::archive_view::may_be_archive_name)
}

fn local_file(entry: &Entry) -> bool {
    !entry.is_dir() && !entry.is_symlink() && !entry.is_cloud_placeholder()
}

impl FolderView {
    pub(crate) fn airdrop_action(&self, file: Option<&Path>, cx: &App) -> Option<Item> {
        let Location::Path(dir) = self.location() else { return None };
        let drives = &self.places.read(cx).drives;
        if self.picking || !local_folder(dir, |letter| drives.iter().find(|d| d.letter == letter).map(|d| d.kind)) {
            return None;
        }
        let (label, icon, path) = if let Some(file) = file {
            let &[ix] = self.acted_on().as_slice() else { return None };
            if !local_file(self.entries.get(ix as usize)?) || file.parent() != Some(dir.as_path()) {
                return None;
            }
            (t!("AirDrop ile gönder (deneysel)…"), L::Send, file.to_path_buf())
        } else {
            (t!("AirDrop ile al (deneysel)…"), L::Download, dir.clone())
        };
        let send = file.is_some();
        Some(Item::action(label, MenuIcon::Lucide(icon), move |window, cx| {
            start(path.clone(), send, window, cx);
        }).enabled(!cx.has_global::<Progress>()))
    }
}

fn start(path: PathBuf, send: bool, window: &mut Window, cx: &mut App) {
    if cx.has_global::<Progress>() {
        return;
    }
    cx.set_global(Progress(if send { t!("AirDrop cihazı aranıyor…") } else { t!("AirDrop ile bir dosya bekleniyor (60 sn)…") }));
    cx.refresh_windows();
    let owner = window.window_handle();
    let (ask, question) = oneshot::channel();
    let (done, result) = oneshot::channel();
    // Listening and waiting for an answer can each take a minute. Keep both off the UI and the shared worker pool.
    let _ = std::thread::Builder::new().name("rf-airdrop".into()).spawn(move || {
        let _ = done.send(transfer(&path, send, ask));
    });
    cx.spawn(async move |cx| {
        let title = t!("AirDrop (deneysel)");
        let mut dialog = None;
        if let Ok((message, answer)) = question.await {
            let _ = owner.update(cx, |_, window, cx| {
                if prompt::active_id(window, cx).is_some() {
                    return;
                }
                let action = if send { t!("Dosyayı gönder") } else { t!("Kabul et") };
                let accept = Button::new(action, Kind::Normal, move |_, _, cx| {
                    if answer.send(()).is_ok() {
                        cx.set_global(Progress(if send { t!("AirDrop ile gönderiliyor…") } else { t!("AirDrop ile alınıyor…") }));
                        cx.refresh_windows();
                    }
                    Ok(())
                });
                // Enter defaults to Cancel. Escape and closing the dialog drop the only sender without approving.
                let cancel = Button::new(t!("İptal"), Kind::Primary, |_, _, _| Ok(()));
                prompt::show(title, Some(message), None, vec![accept, cancel], window, cx);
                dialog = prompt::active_id(window, cx);
            });
        }
        let message = match result.await {
            Ok(Ok(message)) => message,
            Ok(Err(e)) => format!("{}\n{e:#}", t!("AirDrop aktarımı başarısız oldu.")),
            Err(_) => t!("İşlem beklenmedik şekilde sonlandı").to_string(),
        };
        cx.update(|cx| {
            cx.remove_global::<Progress>();
            cx.refresh_windows();
        });
        // A timed-out offer can still be on screen, including as a separate window. Leave other dialogs alone.
        while owner.update(cx, |_, window, cx| {
            if let Some(active) = prompt::active_id(window, cx) {
                if dialog != Some(active) {
                    return false;
                }
                prompt::close(window, cx);
            }
            prompt::notice(title, message.clone(), window, cx);
            true
        }).is_ok_and(|shown| !shown) {
            cx.background_executor().timer(Duration::from_millis(250)).await;
        }
    }).detach();
}

type Question = oneshot::Sender<(String, std::sync::mpsc::Sender<()>)>;

fn approved(ask: Question, message: String) -> bool {
    let (answer, reply) = std::sync::mpsc::channel();
    ask.send((message, answer)).is_ok() && reply.recv_timeout(Duration::from_secs(60)).is_ok()
}

fn transfer(path: &Path, send: bool, ask: Question) -> anyhow::Result<String> {
    let (adapter, link) = rf_win::network::awdl_link().ok_or_else(|| anyhow::anyhow!("{}", t!("Windows'ta etkin bir Apple Wireless Direct Link (AWDL) bağlantısı yok. AirDrop için AWDL uyumlu bir sürücü gerekir.")))?;
    // A drive can be remapped or the selected item replaced after the menu opens.
    let local = t!("AirDrop için yerel bir dosya veya klasör seçin.");
    anyhow::ensure!(!rf_win::drives::is_network_path(path), "{local}");
    let meta = path.symlink_metadata()?;
    anyhow::ensure!(if send { meta.is_file() } else { meta.is_dir() }, "{local}");
    anyhow::ensure!(!rf_win::drives::is_network_path(&path.canonicalize()?), "{local}");
    if !send {
        anyhow::ensure!(rf_win::fileinfo::supports_named_streams(path), "{}", t!("İndirilen dosyaları işaretlemek için NTFS gibi alternatif veri akışlarını destekleyen bir disk seçin."));
    }
    let confirm = |peer: &str, name: &str| {
        let device = if send { t!("Alıcı doğrulanmadı") } else { t!("Gönderen doğrulanmadı") };
        let mut message = format!("{device}\n{peer}\n\n{}\n{name}", t!("Dosya adı"));
        if !send {
            message.push_str(&format!("\n\n{}\n{}", t!("Hedef"), path.display()));
        }
        approved(ask, message)
    };
    if send {
        let name = path.file_name().and_then(|s| s.to_str()).ok_or_else(|| anyhow::anyhow!("{local}"))?;
        // Already active receivers can still respond when Bluetooth is unavailable.
        let wake = rf_win::network::airdrop_wake().ok();
        if rf_nearby::airdrop::send(&adapter, link, path, |peer| {
            drop(wake);
            confirm(peer, name)
        })? {
            return Ok(format!("{}\n{name}", t!("Dosya gönderildi.")));
        }
    } else {
        let mark = |tmp: &Path| Ok(rf_win::fileinfo::mark_downloaded(tmp, "airdrop://nearby")?);
        if let Some(saved) = rf_nearby::airdrop::receive(&adapter, link, path, confirm, mark)? {
            return Ok(format!("{}\n{}", t!("Dosya kaydedildi."), saved.display()));
        }
    }
    Ok(t!("İptal edildi").to_string())
}

#[cfg(test)]
mod tests {
    use super::{approved, local_file, local_folder};
    use futures::channel::oneshot;
    use rf_core::Entry;
    use rf_win::drives::DriveKind;
    use std::path::Path;

    #[test]
    fn only_known_local_folders_offer_airdrop() {
        let disk = |letter| (letter == 'C').then_some(DriveKind::Fixed);
        assert!(local_folder(Path::new(r"C:\Pictures"), disk));
        assert!(!local_folder(Path::new(r"Z:\docs"), |_| Some(DriveKind::Network)));
        for dir in [r"X:\unlisted", r"C:relative", r"\\nas\photos", r"\\?\UNC\nas\photos", "sftp://host/path", r"C:\file.zip", r"C:\file.7z\docs"] {
            assert!(!local_folder(Path::new(dir), disk), "{dir}");
        }
    }

    #[test]
    fn folders_links_and_online_only_files_cannot_be_sent() {
        use rf_core::{EntryKind, attrs};
        let item = |kind, flags| Entry::new("photo.png", kind, 0, 0, 0, flags);
        assert!(local_file(&item(EntryKind::File, 0)));
        assert!(!local_file(&item(EntryKind::Dir, 0)));
        assert!(!local_file(&item(EntryKind::File, attrs::REPARSE_POINT)));
        assert!(!local_file(&item(EntryKind::File, attrs::RECALL_ON_DATA_ACCESS)));
    }

    #[test]
    fn a_missing_or_dismissed_question_never_grants_consent() {
        let (ask, question) = oneshot::channel();
        drop(question);
        assert!(!approved(ask, String::new()));
        for accept in [false, true] {
            let (ask, question) = oneshot::channel();
            let worker = std::thread::spawn(move || approved(ask, String::new()));
            let (_, answer) = futures::executor::block_on(question).unwrap();
            if accept {
                answer.send(()).unwrap();
            }
            drop(answer);
            assert_eq!(worker.join().unwrap(), accept);
        }
    }
}

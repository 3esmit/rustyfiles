//! One explicit AirDrop operation at a time. The folder menu never starts discovery on its own.

use super::FolderView;
use crate::fluent_menu::{self, Item, MenuIcon, MenuView};
use crate::prompt::{self, Button, Kind};
use crate::t;
use futures::channel::oneshot;
use gpui_kit::assets::IconName as L;
use gpui_kit::{AnyWindowHandle, App, AsyncApp, Global, WeakEntity, Window};
use rf_core::{Entry, Location};
use rf_win::drives::DriveKind;
use rf_win::network::awdl::{self, Link, Unavailable};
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

fn enabled(cx: &App) -> bool {
    cx.global::<crate::settings::Settings>().airdrop_enabled
}

fn menu_path<'a>(enabled: bool, dir: &'a Path, items: &'a [PathBuf], has_selection: bool) -> Option<&'a Path> {
    if !enabled {
        return None;
    }
    match items {
        [] if !has_selection => Some(dir),
        [file] if file.parent() == Some(dir) => Some(file),
        _ => None,
    }
}

impl FolderView {
    pub(crate) fn offer_airdrop(&self, items: &[PathBuf], menu: WeakEntity<MenuView>, cx: &mut App) {
        let Some(action) = self.airdrop_action(items, cx) else { return };
        // The bridge can appear or disappear between menu opens even while the internet connection stays the same.
        cx.spawn(async move |cx| {
            if !cx.background_executor().spawn(async { awdl::ready() }).await {
                return;
            }
            cx.update(|cx| {
                if let Some(view) = menu.upgrade() && fluent_menu::is_showing(&view, cx) && enabled(cx) {
                    view.update(cx, |m, cx| {
                        m.append_row(action);
                        cx.notify();
                    });
                }
            });
        }).detach();
    }

    fn airdrop_action(&self, items: &[PathBuf], cx: &App) -> Option<Item> {
        let Location::Path(dir) = self.location() else { return None };
        let path = menu_path(enabled(cx), dir, items, !self.selected.is_empty())?;
        let drives = &self.places.read(cx).drives;
        if self.picking || !local_folder(dir, |letter| drives.iter().find(|d| d.letter == letter).map(|d| d.kind)) {
            return None;
        }
        let send = !items.is_empty();
        let (label, icon) = if send {
            let &[ix] = self.acted_on().as_slice() else { return None };
            if !local_file(self.entries.get(ix as usize)?) {
                return None;
            }
            (t!("AirDrop ile gönder (deneysel)…"), L::Send)
        } else {
            (t!("AirDrop ile al (deneysel)…"), L::Download)
        };
        let path = path.to_path_buf();
        Some(Item::action(label, MenuIcon::Lucide(icon), move |window, cx| {
            start(path.clone(), send, window, cx);
        }).enabled(!cx.has_global::<Progress>()))
    }
}

fn unavailable(error: Unavailable) -> String {
    match error {
        Unavailable::NoLink(radios) => {
            let mut message = t!("AirDrop için etkin bir Apple Wireless Direct Link (AWDL) bağlantısı gerekir. Normal Wi-Fi sürücüsü tek başına bu bağlantıyı sağlamaz.").to_string();
            if !radios.is_empty() {
                message.push_str(&format!("\n\n{}\n{}", t!("Algılanan Wi-Fi bağdaştırıcıları ve sürücüleri"), radios.join("\n")));
            }
            message
        }
        Unavailable::NotReady => t!("AWDL bağdaştırıcısı henüz hazır değil. IPv6 bağlantısı kurulduğunda yeniden deneyin.").to_string(),
        Unavailable::LookupFailed => t!("Windows ağ bağdaştırıcıları okunamadı.").to_string(),
    }
}

async fn choose_link(owner: AnyWindowHandle, cx: &mut AsyncApp) -> Result<Option<Link>, Unavailable> {
    let mut links = cx.background_executor().spawn(async { awdl::links() }).await?;
    if links.len() == 1 {
        return Ok(links.pop());
    }
    let cancel = links.len();
    let Ok(Some(pick)) = owner.update(cx, |_, window, cx| {
        if prompt::active_id(window, cx).is_some() {
            return None;
        }
        let mut labels: Vec<_> = links.iter().map(|l| (l.alias.clone().into(), Kind::Normal)).collect();
        labels.push((t!("İptal").into(), Kind::Normal));
        Some(prompt::pick_rich_with_default(t!("AirDrop (deneysel)"), t!("Bu aktarım için bir AWDL bağdaştırıcısı seçin.").into(), None, labels, cancel, window, cx))
    }) else { return Ok(None) };
    // Closing the owner can leave its dialog alive. Cancel the pending choice then too.
    let (stop, closed) = oneshot::channel();
    let mut stop = Some(stop);
    let _watch = cx.update(|cx| cx.on_window_closed(move |_, id| {
        if id == owner.window_id() {
            stop.take();
        }
    }));
    Ok(picked(links, pick, closed).await)
}

async fn picked<T>(links: Vec<T>, pick: oneshot::Receiver<usize>, closed: oneshot::Receiver<()>) -> Option<T> {
    let futures::future::Either::Right((Ok(ix), _)) = futures::future::select(closed, pick).await else { return None };
    links.into_iter().nth(ix)
}

fn clear_progress(cx: &mut App) {
    cx.remove_global::<Progress>();
    cx.refresh_windows();
}

fn start(path: PathBuf, send: bool, window: &mut Window, cx: &mut App) {
    if !enabled(cx) || cx.has_global::<Progress>() {
        return;
    }
    cx.set_global(Progress(t!("AirDrop bağdaştırıcıları aranıyor…")));
    cx.refresh_windows();
    let owner = window.window_handle();
    cx.spawn(async move |cx| {
        let title = t!("AirDrop (deneysel)");
        let selection = choose_link(owner, cx).await;
        let Ok(Some(link)) = selection else {
            cx.update(clear_progress);
            if let Err(e) = selection {
                let _ = owner.update(cx, |_, window, cx| {
                    if prompt::active_id(window, cx).is_none() {
                        prompt::notice(title, unavailable(e), window, cx);
                    }
                });
            }
            return;
        };
        if !owner.update(cx, |_, _, cx| {
            if !enabled(cx) {
                return false;
            }
            cx.set_global(Progress(if send { t!("AirDrop cihazı aranıyor…") } else { t!("AirDrop ile bir dosya bekleniyor (60 sn)…") }));
            cx.refresh_windows();
            true
        }).unwrap_or(false) {
            cx.update(clear_progress);
            return;
        }
        let (ask, question) = oneshot::channel();
        let (done, result) = oneshot::channel();
        // Listening and waiting for an answer can each take a minute. Keep both off the UI and the shared worker pool.
        let _ = std::thread::Builder::new().name("rf-airdrop".into()).spawn(move || {
            let _ = done.send(transfer(&link, &path, send, ask));
        });
        let mut dialog = None;
        if let Ok((message, peers, answer)) = question.await {
            let _ = owner.update(cx, |_, window, cx| {
                if prompt::active_id(window, cx).is_some() {
                    return;
                }
                // A single peer is already named in the question. Never preselect one of several.
                let selected: Vec<_> = peers.iter().map(|_| std::rc::Rc::new(std::cell::Cell::new(peers.len() == 1))).collect();
                let checks = if peers.len() > 1 {
                    peers.into_iter().zip(&selected).map(|(label, on)| prompt::Check {
                        label: label.into(), note: "".into(), on: on.clone(),
                    }).collect()
                } else { Vec::new() };
                let action = if send { t!("Dosyayı gönder") } else { t!("Kabul et") };
                let accept = Button::new(action, Kind::Normal, move |_, _, cx| {
                    let index = recipient(selected.iter().map(|on| on.get())).ok_or_else(|| t!("Yalnızca bir alıcı seçin.").to_string())?;
                    if answer.send(index).is_ok() {
                        cx.set_global(Progress(if send { t!("AirDrop ile gönderiliyor…") } else { t!("AirDrop ile alınıyor…") }));
                        cx.refresh_windows();
                    }
                    Ok(())
                });
                // Enter defaults to Cancel. Escape and closing the dialog drop the only sender without approving.
                let cancel = Button::new(t!("İptal"), Kind::Primary, |_, _, _| Ok(()));
                prompt::show_with_checks(title, Some(message), Vec::new(), checks, vec![accept, cancel], None, window, cx);
                dialog = prompt::active_id(window, cx);
            });
        }
        let message = match result.await {
            Ok(Ok(message)) => message,
            Ok(Err(e)) => format!("{}\n{e:#}", t!("AirDrop aktarımı başarısız oldu.")),
            Err(_) => t!("İşlem beklenmedik şekilde sonlandı").to_string(),
        };
        cx.update(clear_progress);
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

fn recipient(checked: impl Iterator<Item = bool>) -> Option<usize> {
    let mut choices = checked.enumerate().filter_map(|(i, on)| on.then_some(i));
    let index = choices.next()?;
    choices.next().is_none().then_some(index)
}

type Question = oneshot::Sender<(String, Vec<String>, std::sync::mpsc::Sender<usize>)>;

fn approved(ask: Question, message: String, peers: &[String]) -> Option<usize> {
    if peers.is_empty() { return None; }
    let (answer, reply) = std::sync::mpsc::channel();
    ask.send((message, peers.to_vec(), answer)).ok()?;
    reply.recv_timeout(Duration::from_secs(60)).ok().filter(|&i| i < peers.len())
}

fn transfer(link: &Link, path: &Path, send: bool, ask: Question) -> anyhow::Result<String> {
    // A drive can be remapped or the selected item replaced after the menu opens.
    let local = t!("AirDrop için yerel bir dosya veya klasör seçin.");
    anyhow::ensure!(!rf_win::drives::is_network_path(path), "{local}");
    let meta = path.symlink_metadata()?;
    anyhow::ensure!(if send { meta.is_file() } else { meta.is_dir() }, "{local}");
    anyhow::ensure!(!rf_win::drives::is_network_path(&path.canonicalize()?), "{local}");
    if !send {
        anyhow::ensure!(rf_win::fileinfo::supports_named_streams(path), "{}", t!("İndirilen dosyaları işaretlemek için NTFS gibi alternatif veri akışlarını destekleyen bir disk seçin."));
    }
    let changed = t!("Seçilen AWDL bağlantısı değişti. Aktarımı yeniden başlatın.");
    anyhow::ensure!(link.is_current(), "{changed}");
    let mut replaced = false;
    let confirm = |peers: &[String], name: &str| {
        let mut message = if let [peer] = peers {
            let device = if send { t!("Alıcı doğrulanmadı") } else { t!("Gönderen doğrulanmadı") };
            format!("{device}\n{peer}")
        } else {
            t!("Cihaz adları doğrulanmadı. Bir alıcı seçin.").to_string()
        };
        message.push_str(&format!("\n\n{}\n{name}", t!("Dosya adı")));
        if !send {
            message.push_str(&format!("\n\n{}\n{}", t!("Hedef"), path.display()));
        }
        let index = approved(ask, message, peers)?;
        // A restarted driver can reuse the old interface index while the question is open.
        replaced = !link.is_current();
        (!replaced).then_some(index)
    };
    if send {
        let name = path.file_name().and_then(|s| s.to_str()).ok_or_else(|| anyhow::anyhow!("{local}"))?;
        // Already active receivers can still respond when Bluetooth is unavailable.
        let wake = rf_win::network::airdrop_wake().ok();
        if rf_nearby::airdrop::send(&link.alias, link.address, path, |peers| {
            drop(wake);
            confirm(peers, name)
        })? {
            return Ok(format!("{}\n{name}", t!("Dosya gönderildi.")));
        }
    } else {
        let mark = |tmp: &Path| Ok(rf_win::fileinfo::mark_downloaded(tmp, "airdrop://nearby")?);
        let accept = |peer: &str, name: &str| confirm(&[peer.to_owned()], name).is_some();
        if let Some(saved) = rf_nearby::airdrop::receive(&link.alias, link.address, path, accept, mark)? {
            return Ok(format!("{}\n{}", t!("Dosya kaydedildi."), saved.display()));
        }
    }
    anyhow::ensure!(!replaced, "{changed}");
    Ok(t!("İptal edildi").to_string())
}

#[cfg(test)]
mod tests {
    use super::{Unavailable, approved, local_file, local_folder, menu_path, picked, recipient, unavailable};
    use futures::channel::oneshot;
    use rf_core::Entry;
    use rf_win::drives::DriveKind;
    use std::path::Path;

    #[test]
    fn only_an_explicit_choice_in_an_open_window_selects_a_link() {
        for (answer, close, expected) in [(Some(1), false, Some("awdl1")), (Some(2), false, None), (None, false, None), (Some(0), true, None)] {
            let (select, pick) = oneshot::channel();
            let (stop, closed) = oneshot::channel();
            if close { drop(stop); }
            if let Some(index) = answer { select.send(index).unwrap(); } else { drop(select); }
            assert_eq!(futures::executor::block_on(picked(vec!["awdl0", "awdl1"], pick, closed)), expected);
        }
    }

    #[test]
    fn missing_awdl_shows_the_detected_radios() {
        let radios = vec!["MT7925 (mtkwecx)".to_string(), "RTL8852CE".to_string()];
        let message = unavailable(Unavailable::NoLink(radios.clone()));
        assert!(message.contains(&radios.join("\n")));
        assert!(!unavailable(Unavailable::NoLink(Vec::new())).contains("\n\n"));
    }

    #[test]
    fn airdrop_only_checks_for_an_adapter_after_opt_in_and_for_one_target() {
        let dir = Path::new(r"C:\Pictures");
        let files = [dir.join("one.jpg"), dir.join("two.jpg")];
        assert_eq!(menu_path(false, dir, &[], false), None);
        assert_eq!(menu_path(false, dir, &files[..1], true), None);
        assert_eq!(menu_path(true, dir, &[], false), Some(dir));
        assert_eq!(menu_path(true, dir, &files[..1], true), Some(files[0].as_path()));
        assert_eq!(menu_path(true, dir, &[], true), None);
        assert_eq!(menu_path(true, dir, &files, true), None);
        assert_eq!(menu_path(true, dir, &[dir.join("other\\file.jpg")], true), None);
    }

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
    fn only_one_checked_device_can_receive_the_file() {
        assert_eq!(recipient([true].into_iter()), Some(0));
        assert_eq!(recipient([false, true].into_iter()), Some(1));
        assert_eq!(recipient([false, false].into_iter()), None);
        assert_eq!(recipient([true, true].into_iter()), None);
    }

    #[test]
    fn a_missing_or_dismissed_question_never_grants_consent() {
        let (ask, question) = oneshot::channel();
        drop(question);
        assert_eq!(approved(ask, String::new(), &["Phone".into()]), None);
        assert_eq!(approved(oneshot::channel().0, String::new(), &[]), None);
        for (pick, expected) in [(None, None), (Some(1), Some(1)), (Some(2), None)] {
            let (ask, question) = oneshot::channel();
            let worker = std::thread::spawn(move || approved(ask, String::new(), &["Phone".into(), "Tablet".into()]));
            let (_, peers, answer) = futures::executor::block_on(question).unwrap();
            assert_eq!(peers, ["Phone", "Tablet"]);
            if let Some(index) = pick {
                answer.send(index).unwrap();
            }
            drop(answer);
            assert_eq!(worker.join().unwrap(), expected);
        }
    }
}

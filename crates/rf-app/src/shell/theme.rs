//! A theme chosen while rustyfiles is the Windows shell gets its wallpaper (issue 905). Windows' theme engine writes `CurrentTheme`
//! and then asks Explorer for the picture; with no Explorer the picture never changed. Here `CurrentTheme` is watched (one registry
//! notification, no polling) and the theme's wallpaper is put on the desktop with `rf_win::desktop::themewall`. Its `[Slideshow]`
//! list is rotated by a worker when Explorer is absent (issue 5384).
//!
//! Only in a host the guard started as the shell, and only while no Explorer owns the shell window (Explorer does it itself then).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{RecvTimeoutError, Receiver};
use rf_win::desktop::regnotify::{RegWatch, watch_keys_with};
use rf_win::desktop::themewall::{self, ThemeSlideshow};
use rf_win::shellhost::ShellMode;

const THEMES: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes";

static WATCH: Mutex<Option<RegWatch>> = Mutex::new(None);

struct ActiveSlideshow {
    theme: PathBuf,
    slideshow: ThemeSlideshow,
    next_at: Instant,
}

/// Starts the watch for the rest of the process. Call once, in a host the guard started as the shell.
pub fn watch() {
    let initial = themewall::current_theme();
    let last: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(initial.clone()));
    let (tx, rx) = crossbeam_channel::unbounded();
    let changed_tx = tx.clone();
    let w = watch_keys_with(
        &[THEMES],
        false,
        Arc::new(move |_| {
            let now = themewall::current_theme();
            {
                let mut seen = last.lock().unwrap_or_else(|e| e.into_inner());
                if *seen == now {
                    return;
                }
                seen.clone_from(&now);
            }
            if let Err(e) = changed_tx.send((now, true)) {
                log::warn!("shell: theme wallpaper update was not queued: {e}");
            }
        }),
    );
    *WATCH.lock().unwrap_or_else(|e| e.into_inner()) = Some(w);
    if let Err(e) = tx.send((initial, false)) {
        log::warn!("shell: initial theme wallpaper was not queued: {e}");
    }
    if let Err(e) = std::thread::Builder::new().name("rf-theme-wallpaper".into()).spawn(move || follow_theme(rx)) {
        log::warn!("shell: theme wallpaper follower could not start: {e}");
    }
}

fn follow_theme(rx: Receiver<(Option<PathBuf>, bool)>) {
    let mut active: Option<ActiveSlideshow> = None;
    loop {
        let wait = active
            .as_ref()
            .map(|s| s.next_at.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_secs(24 * 60 * 60));
        match rx.recv_timeout(wait) {
            Ok((theme, changed)) => active = theme.and_then(|theme| configure_theme(theme, changed)),
            Err(RecvTimeoutError::Timeout) => {
                let Some(slideshow) = active.as_mut() else { continue };
                match themewall::slideshow(&slideshow.theme) {
                    Ok(Some(latest)) => slideshow.slideshow = latest,
                    Ok(None) => {
                        log::warn!("shell: the active theme no longer has a slideshow");
                        active = None;
                        continue;
                    }
                    Err(why) => {
                        log::warn!("shell: the active theme slideshow could not be reread: {why}");
                        active = None;
                        continue;
                    }
                }
                if super::live::current() == Some(ShellMode::Shell) {
                    if let Err(why) = advance(&slideshow.theme, &slideshow.slideshow) {
                        log::warn!("shell: slideshow did not advance: {why}");
                    }
                }
                slideshow.next_at = Instant::now() + Duration::from_millis(slideshow.slideshow.interval_ms);
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn configure_theme(theme: PathBuf, changed: bool) -> Option<ActiveSlideshow> {
    if super::live::current() != Some(ShellMode::Shell) {
        return None;
    }
    match themewall::slideshow(&theme) {
        Ok(Some(slideshow)) => {
            let current = themewall::current_wallpaper();
            if !current.as_deref().is_some_and(|p| {
                slideshow.pictures.iter().any(|candidate| candidate.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy()))
            }) {
                let Some(picture) = themewall::next_picture(&slideshow, None, random_seed()) else { return None };
                if let Err(why) = themewall::apply_slideshow_picture(&theme, &picture) {
                    log::info!("shell: slideshow was left as it is: {why}");
                    return None;
                }
            }
            log::info!("shell: the theme slideshow is running");
            Some(ActiveSlideshow { theme, next_at: Instant::now() + Duration::from_millis(slideshow.interval_ms), slideshow })
        }
        Ok(None) => {
            if !changed {
                return None;
            }
            match themewall::apply(&theme) {
                Ok(_) => log::info!("shell: a theme was chosen, its wallpaper is on the desktop"),
                Err(why) => log::info!("shell: a theme was chosen, its wallpaper was left as it is: {why}"),
            }
            None
        }
        Err(why) => {
            log::info!("shell: a theme was chosen, its wallpaper was left as it is: {why}");
            None
        }
    }
}

fn advance(theme: &std::path::Path, slideshow: &ThemeSlideshow) -> Result<(), String> {
    let Some(picture) = themewall::next_picture(slideshow, themewall::current_wallpaper().as_deref(), random_seed()) else {
        return Err("the theme slideshow has no pictures".into());
    };
    themewall::apply_slideshow_picture(theme, &picture).map(|_| ())
}

fn random_seed() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

/// Advances a theme slideshow while RustyFiles owns the shell (issue 5384).
/// `false` means the current theme has no slideshow definition.
pub fn advance_slideshow() -> anyhow::Result<bool> {
    if super::live::current() != Some(ShellMode::Shell) {
        return Ok(false);
    }
    let Some(theme) = themewall::current_theme() else { return Ok(false) };
    let Some(slideshow) = themewall::slideshow(&theme).map_err(|e| anyhow::anyhow!("{e}"))? else { return Ok(false) };
    advance(&theme, &slideshow).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(true)
}

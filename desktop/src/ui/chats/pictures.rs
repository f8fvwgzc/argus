//! The pictures of a message that is being written: pasted, dropped on the box or chosen. Codex reads
//! a picture from its file, so a pasted one becomes a file in the app's cache folder first.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gpui::{
    AnyElement, App, ClipboardEntry, ClipboardItem, Context, Entity, Image, ImageFormat, InteractiveElement as _,
    IntoElement as _, ParentElement as _, PathPromptOptions, Pixels, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::h_flex;
use gpui_component::input::TextareaState;

use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::chat::picture;
use crate::ui::composer::Extras;
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::widgets::{Tone, wide_tip};
use crate::ui::{icons, parts};

/// The pictures Codex can look at, by the end of their file name.
const KINDS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];
/// Why a chat with Argus's own agent takes none.
pub const NOT_OWN: &str = "Argus agent cannot look at pictures. Remove them, or choose a model of Codex.";
const WRONG_KIND: &str = "Codex cannot look at this kind of picture. Save it as PNG or JPEG and add the file.";
/// Side of a picture in the message box.
const THUMB: Pixels = px(56.);
/// How long the file of a pasted picture stays.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The files of the pictures, in the order they were added.
pub struct Pictures {
    state: Entity<AppState>,
    files: Vec<PathBuf>,
}

impl Pictures {
    pub fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            files: Vec::new(),
        }
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// As a message names them.
    pub fn paths(&self) -> Vec<String> {
        self.files.iter().map(|f| f.to_string_lossy().into_owned()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Gives the box the pictures of another message.
    pub fn set(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.files = files;
        cx.notify();
    }

    /// Adds the pictures among `files`; the others come back.
    fn add(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) -> Vec<PathBuf> {
        let (pictures, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|file| is_picture(file));
        for file in pictures {
            if !self.files.contains(&file) {
                self.files.push(file);
            }
        }
        cx.notify();
        others
    }

    fn remove(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.files.len() {
            self.files.remove(ix);
            cx.notify();
        }
    }

    fn say(&self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.say(text, Tone::Bad, cx));
    }

    fn paste(&mut self, picture: &Image, cx: &mut Context<Self>) {
        match cache_folder().map(|folder| keep(&folder, picture)) {
            Some(Ok(Some(file))) => _ = self.add(vec![file], cx),
            Some(Ok(None)) => self.say(WRONG_KIND, cx),
            Some(Err(error)) => self.say(format!("The picture could not be saved: {error}"), cx),
            None => self.say("The picture could not be saved: there is no home folder.", cx),
        }
    }

    /// Asks for picture files.
    fn choose(&mut self, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn(async move |this, cx| {
            let files = match asked.await {
                Ok(Ok(Some(files))) => files,
                Ok(Err(error)) => {
                    this.update(cx, |this, cx| this.say(error.to_string(), cx)).ok();
                    return;
                }
                // Cancelled, or the dialog is gone without an answer.
                Ok(Ok(None)) | Err(_) => return,
            };
            this.update(cx, |this, cx| {
                if !this.add(files, cx).is_empty() {
                    this.say(WRONG_KIND, cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

/// What the message box does with pictures: it shows them over the text, and takes what is pasted
/// or dropped. The path of any other file goes into the text.
pub fn extras(pictures: &Entity<Pictures>, input: &Entity<TextareaState>, p: &Palette, cx: &App) -> Extras {
    let take = {
        let (pictures, input) = (pictures.clone(), input.clone());
        move |files: Vec<PathBuf>, window: &mut Window, cx: &mut App| {
            let others = pictures.update(cx, |pictures, cx| pictures.add(files, cx));
            if !others.is_empty() {
                input.update(cx, |input, cx| {
                    let text = as_text(&others, &input.value());
                    input.insert(text, window, cx)
                });
            }
        }
    };
    let (drop, pasted) = (take.clone(), pictures.clone());
    Extras {
        shown: shown(pictures, input, p, cx),
        on_paste: Box::new(move |clipboard: &ClipboardItem, window, cx| {
            for entry in clipboard.entries() {
                match entry {
                    ClipboardEntry::ExternalPaths(files) => take(files.paths().to_vec(), window, cx),
                    ClipboardEntry::Image(picture) => pasted.update(cx, |pictures, cx| pictures.paste(picture, cx)),
                    ClipboardEntry::String(_) => continue,
                }
                return true;
            }
            false
        }),
        on_drop: Box::new(move |files, window, cx| drop(files.to_vec(), window, cx)),
    }
}

/// The button that asks for picture files.
pub fn button(id: &'static str, pictures: &Entity<Pictures>) -> AnyElement {
    let pictures = pictures.clone();
    parts::row_button(id, icons::image(), "Add pictures. You can also paste or drop them.")
        .on_click(move |_, _, cx| pictures.update(cx, |pictures, cx| pictures.choose(cx)))
        .into_any_element()
}

/// The pictures as they lie in the box, each with a button that takes it out.
fn shown(pictures: &Entity<Pictures>, input: &Entity<TextareaState>, p: &Palette, cx: &App) -> Option<AnyElement> {
    let files = &pictures.read(cx).files;
    if files.is_empty() {
        return None;
    }
    let thumbs = files.iter().enumerate().map(|(ix, file)| {
        let (pictures, input) = (pictures.clone(), input.clone());
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        div()
            .id(("picture", ix))
            .relative()
            .flex_none()
            .child(picture(file, THUMB, p))
            .tooltip(wide_tip(file.to_string_lossy().into_owned()))
            .child(
                Button::new(("picture-remove", ix))
                    .icon(icons::dense::close().size(px(12.)).text_color(p.ink))
                    // The least size for a click, in the corner of the picture.
                    .dense_icon()
                    .absolute()
                    .top(px(2.))
                    .right(px(2.))
                    .rounded_full()
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.line_strong)
                    .accessibility_label(format!("Remove {name}"))
                    .tooltip("Remove")
                    .on_click(move |_, window, cx| {
                        pictures.update(cx, |pictures, cx| pictures.remove(ix, cx));
                        // The button goes, and would take the focus with it.
                        input.update(cx, |input, cx| input.focus(window, cx));
                    }),
            )
    });
    Some(
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(theme::SM)
            .children(thumbs)
            .into_any_element(),
    )
}

fn is_picture(file: &Path) -> bool {
    let kind = file.extension().map(|kind| kind.to_string_lossy().to_lowercase());
    kind.is_some_and(|kind| KINDS.contains(&kind.as_str()))
}

/// `files` without those that were sent.
pub fn without(files: Vec<PathBuf>, sent: &[String]) -> Vec<PathBuf> {
    let is_sent = |file: &PathBuf| sent.iter().any(|path| Path::new(path) == file);
    files.into_iter().filter(|file| !is_sent(file)).collect()
}

/// Paths as they go into the text `before`, apart from its last word: one with a space in quotes.
fn as_text(files: &[PathBuf], before: &str) -> String {
    let quoted = |file: &PathBuf| match file.to_string_lossy() {
        path if path.contains(' ') => format!("\"{path}\""),
        path => path.into_owned(),
    };
    let apart = if before.ends_with(|c: char| !c.is_whitespace()) {
        " "
    } else {
        ""
    };
    apart.to_string() + &files.iter().map(quoted).collect::<Vec<_>>().join(" ")
}

/// Where pasted pictures are kept: macOS may empty it when the disk is full.
fn cache_folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    Some(PathBuf::from(home).join("Library/Caches/io.github.f8fvwgzc.argus/pictures"))
}

/// Writes a pasted picture into `folder`, the same one only once; `None` for a kind Codex does not
/// read.
fn keep(folder: &Path, picture: &Image) -> std::io::Result<Option<PathBuf>> {
    let kind = match picture.format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        _ => return Ok(None),
    };
    let file = folder.join(format!("{:016x}.{kind}", picture.id));
    let is_there = std::fs::metadata(&file).is_ok_and(|there| there.len() == picture.bytes.len() as u64);
    if is_there {
        let there = std::fs::File::options().append(true).open(&file)?;
        there.set_modified(SystemTime::now())?;
    } else {
        std::fs::create_dir_all(folder)?;
        std::fs::write(&file, &picture.bytes)?;
    }
    tidy(folder);
    Ok(Some(file))
}

/// Deletes pictures that were pasted more than [`KEPT`] ago: Codex has read them long since.
fn tidy(folder: &Path) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let pasted = file.metadata().and_then(|about| about.modified());
        if pasted.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > KEPT)) {
            _ = std::fs::remove_file(file.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pictures_codex_can_look_at_are_taken() {
        for name in ["a.png", "b.JPG", "c.jpeg", "d.gif", "e.webp"] {
            assert!(is_picture(Path::new(name)), "{name}");
        }
        for name in ["a.heic", "b.svg", "c.tiff", "d.rs", "png", ".png", ""] {
            assert!(!is_picture(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn other_files_go_into_the_text_by_their_path() {
        let files = ["/src/shop/a.rs", "/My Files/b.txt"].map(PathBuf::from);
        let paths = "/src/shop/a.rs \"/My Files/b.txt\"";
        for before in ["", "look at ", "look at\n"] {
            assert_eq!(as_text(&files, before), paths, "{before:?}");
        }
        assert_eq!(as_text(&files, "look at"), format!(" {paths}"));
    }

    #[test]
    fn what_was_added_while_the_message_was_on_its_way_stays() {
        let files = ["/a.png", "/b.png", "/c.png"].map(PathBuf::from).to_vec();
        let left = without(files, &["/a.png".into(), "/b.png".into()]);
        assert_eq!(left, [PathBuf::from("/c.png")]);
    }

    #[test]
    fn a_pasted_picture_becomes_one_file() {
        let folder = std::env::temp_dir().join(format!("argus-desktop-pictures-{}", std::process::id()));
        let picture = |format, bytes: &[u8]| Image {
            format,
            bytes: bytes.to_vec(),
            id: 0xabc,
        };
        let file = keep(&folder, &picture(ImageFormat::Png, b"one")).unwrap().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"one");
        assert_eq!(file.file_name().unwrap(), "0000000000000abc.png");
        assert_eq!(
            keep(&folder, &picture(ImageFormat::Png, b"one")).unwrap(),
            Some(file.clone())
        );
        assert_eq!(keep(&folder, &picture(ImageFormat::Tiff, b"one")).unwrap(), None);
        // A file that was cut off is written again.
        std::fs::write(&file, b"o").unwrap();
        keep(&folder, &picture(ImageFormat::Png, b"one")).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"one");
        // One from long ago goes when another is pasted, but not the one that is pasted.
        let old = folder.join("old.png");
        for file in [&old, &file] {
            std::fs::write(file, b"one").unwrap();
            let file = std::fs::File::options().append(true).open(file).unwrap();
            file.set_modified(SystemTime::now() - 2 * KEPT).unwrap();
        }
        keep(&folder, &picture(ImageFormat::Png, b"one")).unwrap();
        assert!(file.exists() && !old.exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

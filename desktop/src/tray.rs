//! The menu-bar status item (`NSStatusItem`), ported from the tray spike
//! (`.notes/tray-spike-src/main.rs`).
//!
//! - Left click: [`TrayCommand::TogglePanel`] with the item's position, so `panel.rs` can open
//!   the popup right under it. If the position cannot be read, or the user chose the menu in
//!   prefs (`"panel": "menu"`), the classic menu opens instead.
//! - Right click or control-click: the menu (status line, Start/Stop proxy, Open Argus, Quit).
//!
//! AppKit callbacks never touch gpui: they only send a [`TrayCommand`] into a `futures` channel,
//! and a `cx.spawn` loop in `main` applies it (gpui keeps `App` in a `RefCell`; a callback that
//! ran while gpui held the borrow would panic).

#[cfg(not(target_os = "macos"))]
use futures::channel::mpsc::UnboundedSender;

/// Where the status item sits, for placing the panel under it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    /// `CGDirectDisplayID` of the screen with the status item (gpui's `DisplayId` on macOS).
    pub display_id: u32,
    /// Horizontal centre of the item, from the screen's left edge, in points.
    pub center_x: f32,
    /// Bottom edge of the item, from the screen's top edge, in points.
    pub bottom: f32,
}

/// What a click on the status item or its menu asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrayCommand {
    /// Left click: open the panel under the item, or close it if open.
    TogglePanel(Anchor),
    OpenWindow,
    StartDaemon,
    StopDaemon,
    Quit,
}

#[cfg(target_os = "macos")]
pub use mac::Tray;

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::Cell;
    use std::ptr;

    use futures::channel::mpsc::UnboundedSender;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, Sel};
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSApplication, NSEventMask, NSEventModifierFlags, NSEventType, NSImage, NSMenu, NSMenuItem, NSStatusBar,
        NSStatusItem, NSVariableStatusItemLength,
    };
    use objc2_foundation::{NSNumber, NSString, ns_string};

    use super::{Anchor, TrayCommand};

    pub struct Ivars {
        commands: UnboundedSender<TrayCommand>,
        item: Retained<NSStatusItem>,
        menu: Retained<NSMenu>,
        menu_mode: Cell<bool>,
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and Target does not implement Drop.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ArgusStatusItemTarget"]
        #[ivars = Ivars]
        pub struct Target;

        impl Target {
            #[unsafe(method(statusClicked:))]
            fn status_clicked(&self, _sender: Option<&AnyObject>) {
                let mtm = self.mtm();
                let secondary = NSApplication::sharedApplication(mtm).currentEvent().is_some_and(|event| {
                    event.r#type() == NSEventType::RightMouseUp
                        || event.modifierFlags().contains(NSEventModifierFlags::Control)
                });
                if secondary || self.ivars().menu_mode.get() {
                    self.show_menu(mtm);
                    return;
                }
                match anchor_of(&self.ivars().item, mtm) {
                    Some(anchor) => self.send(TrayCommand::TogglePanel(anchor)),
                    None => self.show_menu(mtm),
                }
            }

            #[unsafe(method(openArgus:))]
            fn open_argus(&self, _sender: Option<&AnyObject>) {
                self.send(TrayCommand::OpenWindow);
            }

            #[unsafe(method(startDaemon:))]
            fn start_daemon(&self, _sender: Option<&AnyObject>) {
                self.send(TrayCommand::StartDaemon);
            }

            #[unsafe(method(stopDaemon:))]
            fn stop_daemon(&self, _sender: Option<&AnyObject>) {
                self.send(TrayCommand::StopDaemon);
            }

            #[unsafe(method(quitArgus:))]
            fn quit_argus(&self, _sender: Option<&AnyObject>) {
                self.send(TrayCommand::Quit);
            }
        }
    );

    impl Target {
        fn send(&self, command: TrayCommand) {
            let _ = self.ivars().commands.unbounded_send(command);
        }

        /// Pops the menu under the item. Runs from an AppKit callback, never inside gpui.
        fn show_menu(&self, mtm: MainThreadMarker) {
            let item = &self.ivars().item;
            item.setMenu(Some(&self.ivars().menu));
            if let Some(button) = item.button(mtm) {
                // SAFETY: a nil sender is allowed; with a menu set the click opens the menu.
                unsafe { button.performClick(None) };
            }
            item.setMenu(None);
        }
    }

    /// Position of the status item on its screen.
    fn anchor_of(item: &NSStatusItem, mtm: MainThreadMarker) -> Option<Anchor> {
        let button = item.button(mtm)?;
        let window = button.window()?;
        let frame = window.frame();
        let screen = window.screen()?;
        let screen_frame = screen.frame();
        let description = screen.deviceDescription();
        let number = description.objectForKey(ns_string!("NSScreenNumber"))?;
        let display_id = number.downcast_ref::<NSNumber>()?.unsignedIntValue();
        let top = screen_frame.origin.y + screen_frame.size.height;
        Some(Anchor {
            display_id,
            center_x: (frame.origin.x + frame.size.width / 2.0 - screen_frame.origin.x) as f32,
            bottom: (top - frame.origin.y) as f32,
        })
    }

    /// The installed status item. Keep it alive (in a gpui `Global`); dropping it removes the
    /// item from the menu bar.
    pub struct Tray {
        target: Retained<Target>,
        status_line: Retained<NSMenuItem>,
        start: Retained<NSMenuItem>,
        stop: Retained<NSMenuItem>,
    }

    impl Tray {
        /// Installs the status item. Call on the main thread inside `Application::run`.
        pub fn install(commands: UnboundedSender<TrayCommand>) -> Option<Self> {
            let mtm = MainThreadMarker::new()?;
            let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
            let menu = NSMenu::new(mtm);
            menu.setAutoenablesItems(false);
            let ivars = Ivars {
                commands,
                item: item.clone(),
                menu: menu.clone(),
                menu_mode: Cell::new(false),
            };
            let target: Retained<Target> = {
                let this = Target::alloc(mtm).set_ivars(ivars);
                // SAFETY: NSObject's designated initializer is `init`.
                unsafe { msg_send![super(this), init] }
            };

            let status_line = menu_item(mtm, "Argus: connecting…", None, "", &target);
            status_line.setEnabled(false);
            let start = menu_item(mtm, "Start proxy", Some(sel!(startDaemon:)), "", &target);
            let stop = menu_item(mtm, "Stop proxy", Some(sel!(stopDaemon:)), "", &target);
            menu.addItem(&status_line);
            menu.addItem(&start);
            menu.addItem(&stop);
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            menu.addItem(&menu_item(mtm, "Open Argus", Some(sel!(openArgus:)), "o", &target));
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            menu.addItem(&menu_item(mtm, "Quit Argus", Some(sel!(quitArgus:)), "q", &target));

            let button = item.button(mtm)?;
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                ns_string!("eye.circle"),
                Some(ns_string!("Argus")),
            );
            match image {
                Some(image) => {
                    // Template images follow the menu bar's light/dark tint.
                    image.setTemplate(true);
                    button.setImage(Some(&image));
                }
                None => button.setTitle(ns_string!("Argus")),
            }
            button.setToolTip(Some(ns_string!("Argus")));
            let target_object: &AnyObject = &target;
            // SAFETY: the target implements `statusClicked:` with the `(id)sender` signature and
            // `Tray` keeps it alive as long as the item.
            unsafe {
                button.setTarget(Some(target_object));
                button.setAction(Some(sel!(statusClicked:)));
            }
            button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
            Some(Self {
                target,
                status_line,
                start,
                stop,
            })
        }

        /// Updates the menu's status line, the Start/Stop items and the tooltip.
        /// `running`: `None` while unknown.
        pub fn set_status(&self, running: Option<bool>, line: &str) {
            self.status_line.setTitle(&NSString::from_str(line));
            self.start.setEnabled(running != Some(true));
            self.stop.setEnabled(running != Some(false));
            if let Some(mtm) = MainThreadMarker::new()
                && let Some(button) = self.target.ivars().item.button(mtm)
            {
                button.setToolTip(Some(&NSString::from_str(line)));
            }
        }

        /// `true`: a left click opens the menu instead of the panel.
        pub fn set_menu_mode(&self, menu: bool) {
            self.target.ivars().menu_mode.set(menu);
        }

        /// The item's position right now.
        pub fn anchor(&self) -> Option<Anchor> {
            anchor_of(&self.target.ivars().item, MainThreadMarker::new()?)
        }

        /// Clicks the item the way the mouse does, on the next run-loop turn (outside any gpui
        /// borrow). Used by the self-test.
        pub fn click_later(&self) {
            let Some(mtm) = MainThreadMarker::new() else { return };
            if let Some(button) = self.target.ivars().item.button(mtm) {
                let none: *const AnyObject = ptr::null();
                // SAFETY: `performClick:` takes one object argument; nil is allowed. The delayed
                // perform retains the button until it runs.
                let () = unsafe {
                    msg_send![&*button, performSelector: sel!(performClick:), withObject: none, afterDelay: 0.0f64]
                };
            }
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            NSStatusBar::systemStatusBar().removeStatusItem(&self.target.ivars().item);
        }
    }

    fn menu_item(
        mtm: MainThreadMarker,
        title: &str,
        action: Option<Sel>,
        key_equivalent: &str,
        target: &Target,
    ) -> Retained<NSMenuItem> {
        // SAFETY: `action` is a selector Target implements with the `(id)sender` signature.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                action,
                &NSString::from_str(key_equivalent),
            )
        };
        let target: &AnyObject = target;
        // SAFETY: the target responds to `action`; Tray keeps it alive.
        unsafe { item.setTarget(Some(target)) };
        item
    }
}

/// No status item outside macOS.
#[cfg(not(target_os = "macos"))]
pub struct Tray;

#[cfg(not(target_os = "macos"))]
impl Tray {
    pub fn install(_commands: UnboundedSender<TrayCommand>) -> Option<Self> {
        None
    }
    pub fn set_status(&self, _running: Option<bool>, _line: &str) {}
    pub fn set_menu_mode(&self, _menu: bool) {}
    pub fn anchor(&self) -> Option<Anchor> {
        None
    }
    pub fn click_later(&self) {}
}

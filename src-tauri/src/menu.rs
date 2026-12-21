//! The macOS application menu (ADR 027).
//!
//! Tauri builds a default macOS menu when the application supplies none. Its Quit item sends
//! `terminate:`, and with tauri 2.11 and tao 0.35 that raises only `RunEvent::Exit`, which no
//! handler can prevent. `Cmd+Q` would then skip the quit confirmation, and it would skip the
//! export cancel of ADR 017, which acts on `RunEvent::ExitRequested`.
//!
//! This menu is the default menu with three changes. The Quit item is an ordinary item on
//! `Cmd+Q`, and [`handle_menu_event`] answers it with `exit(0)`. That call raises
//! `ExitRequested`, so the quit goes through the gate in `commands::quit` and the dialog of
//! the frontend. The application submenu also gets Show All, which the default menu omits and
//! the standard macOS application menu has. And the menu holds the commands of the
//! application: Settings in the application submenu, and Open, Save, Save As, Autosaves, Export,
//! Export Frame, Recognize Speech and Save Subtitles in the File submenu.
//!
//! # The command items
//!
//! A command item is an ordinary item. Open, Save, Save As, Autosaves, Export, Export Frame,
//! Recognize Speech and Save Subtitles bring the main window forward and send it
//! [`MENU_ACTION_EVENT`] with the name of their action, and Rust decides nothing else. The frontend runs that action with the
//! conditions of the window keyboard layer (ADR 026), and it does nothing while a dialog or a
//! menu of the page is open.
//! The items stay enabled, as the Quit item does, because only the frontend knows whether the
//! action can run.
//! The main window comes forward first, because the items also work while the Settings window
//! has the focus, and the action runs in the main window.
//!
//! The Settings item opens the Settings window itself, or brings it forward
//! (`commands::settings_window`). That window is independent of the main window, so a dialog
//! of the main window does not stop it from opening, and the item needs no frontend.
//!
//! Each item carries the accelerator of its row in the key table of ADR 026, and an item whose
//! action has no row there (ADR 067), such as Save As, Autosaves, Recognize Speech and Save
//! Subtitles, has no accelerator. The key press goes to the page first. `WKWebView` takes every key equivalent
//! while it is the first responder, and it sends the key press to the page. It gives the key
//! press back to AppKit, and so to this menu, only when the page did not cancel it. The
//! keyboard layer cancels every key press that it acts on. One key press therefore runs the
//! action once: through the layer when the page cancels it, and through this menu when the page
//! does not. If a later AppKit, WebKit or wry gave the menu the key press first, the page would
//! not get it, and the action would still run once.
//!
//! # Language
//!
//! The labels are English, as the labels of the default menu are. The macOS menu does not
//! follow the language of the interface (ADR 011).
//!
//! Windows has no application menu. Tauri builds the default menu only on macOS, and this
//! module is compiled only there.

use tauri::menu::{
    AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu, HELP_SUBMENU_ID,
    WINDOW_SUBMENU_ID,
};
use tauri::{AppHandle, Emitter, Manager, Runtime};

/// The identifier of the Quit item. [`handle_menu_event`] matches events on it.
const QUIT_MENU_ITEM_ID: &str = "quipclip.quit";

/// The accelerator of the Quit item. It is the accelerator of the default Quit item.
const QUIT_ACCELERATOR: &str = "CmdOrCtrl+Q";

/// The event that a command item sends to the frontend. Its payload is the name of the action,
/// one of the [`MenuAction::Frontend`] values of [`COMMAND_ITEMS`].
///
/// `src/lib/ipc.ts` holds the same name in `BACKEND_EVENTS.MENU_ACTION`, and
/// `src/lib/ipc.test.ts` reads this line to compare the two.
pub const MENU_ACTION_EVENT: &str = "app:menu-action";

/// What a command item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    /// Opens the Settings window, or brings it forward, in Rust.
    OpenSettingsWindow,
    /// Sends [`MENU_ACTION_EVENT`] to the main window with this action name. It is the name of
    /// the action in `src/components/layout/shortcutBindings.ts`.
    Frontend(&'static str),
}

/// One menu item that runs a command of the application.
struct CommandItem {
    /// The identifier of the item. [`handle_menu_event`] matches events on it.
    id: &'static str,
    /// The label. It is the label of the same action in the File menu of the title bar, in
    /// English.
    label: &'static str,
    /// The accelerator. It is the key of the same action in the key table of ADR 026, or `None`
    /// for an action with no key (ADR 067).
    accelerator: Option<&'static str>,
    action: MenuAction,
}

/// Settings, in the application submenu.
const SETTINGS_ITEM: CommandItem = CommandItem {
    id: "quipclip.settings",
    label: "Settings…",
    accelerator: Some("CmdOrCtrl+,"),
    action: MenuAction::OpenSettingsWindow,
};

/// Open, in the File submenu (ADR 072). It takes videos and project files. Its action keeps the
/// name `openMedia` of the key table.
const OPEN_MEDIA_ITEM: CommandItem = CommandItem {
    id: "quipclip.open-media",
    label: "Open…",
    accelerator: Some("CmdOrCtrl+O"),
    action: MenuAction::Frontend("openMedia"),
};

/// Save, in the File submenu (ADR 072). It writes the file of the project, or opens the save
/// dialog for a project with no file.
const SAVE_ITEM: CommandItem = CommandItem {
    id: "quipclip.save",
    label: "Save",
    accelerator: Some("CmdOrCtrl+S"),
    action: MenuAction::Frontend("saveProject"),
};

/// Save As, in the File submenu (ADR 072). It has no key, because `CmdOrCtrl+Shift+S` is Export
/// Frame (ADR 069).
const SAVE_AS_ITEM: CommandItem = CommandItem {
    id: "quipclip.save-as",
    label: "Save As…",
    accelerator: None,
    action: MenuAction::Frontend("saveProjectAs"),
};

/// Autosaves, in the File submenu after Save As (ADR 089). It opens the Autosaves dialog, the list
/// of the autosave entries. It has no key.
const AUTOSAVES_ITEM: CommandItem = CommandItem {
    id: "quipclip.autosaves",
    label: "Autosaves…",
    accelerator: None,
    action: MenuAction::Frontend("openAutosaves"),
};

/// Export, in the File submenu.
const EXPORT_ITEM: CommandItem = CommandItem {
    id: "quipclip.export",
    label: "Export…",
    accelerator: Some("CmdOrCtrl+E"),
    action: MenuAction::Frontend("export"),
};

/// Export Frame, in the File submenu (ADR 069). The title bar of Windows has no item for it, so
/// its label is the name of the action in the transport bar, with the ellipsis of an item that
/// opens a dialog.
const EXPORT_FRAME_ITEM: CommandItem = CommandItem {
    id: "quipclip.export-frame",
    label: "Export Frame…",
    accelerator: Some("CmdOrCtrl+Shift+S"),
    action: MenuAction::Frontend("exportFrame"),
};

/// Recognize Speech, in the File submenu after Export Frame (ADR 085). It opens the Recognize
/// Speech dialog. It has no key. This menu is the menu of macOS, the one target that recognizes
/// speech, so the item has no condition of its own.
const RECOGNIZE_SPEECH_ITEM: CommandItem = CommandItem {
    id: "quipclip.recognize-speech",
    label: "Recognize Speech…",
    accelerator: None,
    action: MenuAction::Frontend("recognizeSpeech"),
};

/// Save Subtitles, in the File submenu after Recognize Speech (ADR 085). It saves the result of
/// the last recognition as a SubRip file. It has no key. It stays enabled, as each command item
/// does, and the page does nothing when the result is not current.
const SAVE_SUBTITLES_ITEM: CommandItem = CommandItem {
    id: "quipclip.save-subtitles",
    label: "Save Subtitles…",
    accelerator: None,
    action: MenuAction::Frontend("saveSubtitles"),
};

/// Every command item. [`menu_action_for`] reads this list.
const COMMAND_ITEMS: [&CommandItem; 9] = [
    &SETTINGS_ITEM,
    &OPEN_MEDIA_ITEM,
    &SAVE_ITEM,
    &SAVE_AS_ITEM,
    &AUTOSAVES_ITEM,
    &EXPORT_ITEM,
    &EXPORT_FRAME_ITEM,
    &RECOGNIZE_SPEECH_ITEM,
    &SAVE_SUBTITLES_ITEM,
];

/// Builds the menu item of one command. The item is always enabled (see the module comment).
fn command_menu_item<R: Runtime>(
    handle: &AppHandle<R>,
    item: &CommandItem,
) -> tauri::Result<MenuItem<R>> {
    MenuItem::with_id(handle, item.id, item.label, true, item.accelerator)
}

/// Builds the application menu. It is the menu that `tauri::menu::Menu::default` builds on
/// macOS, with the Quit item replaced, Show All added, and the command items added.
///
/// The application submenu has the standard macOS order: About, Settings, Services, the Hide
/// and Show items, and Quit. The File submenu has Open, Save, Save As, Autosaves, Export,
/// Export Frame, Recognize Speech, Save Subtitles, and Close Window. Close Window is the predefined item of the
/// default File submenu. It raises the close request of the window, so the quit decision of
/// ADR 027 still runs.
///
/// The Window and Help submenus keep the identifiers of the default menu. Tauri registers the
/// submenus with those identifiers as the Window menu and the Help menu of the application,
/// and macOS then adds the open windows and the help search to them.
pub fn build_app_menu<R: Runtime>(handle: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let package = handle.package_info();
    let config = handle.config();
    let about = AboutMetadata {
        name: Some(package.name.clone()),
        version: Some(package.version.to_string()),
        // The source of the build, which macOS shows in parentheses after the version (ADR
        // 047). A build with no git checkout keeps the bundle version there.
        short_version: crate::build_info::BuildSource::current().map(|source| source.label()),
        copyright: config.bundle.copyright.clone(),
        authors: config
            .bundle
            .publisher
            .clone()
            .map(|publisher| vec![publisher]),
        ..Default::default()
    };

    // The same label as the default Quit item: "Quit" and the application name.
    let quit = MenuItem::with_id(
        handle,
        QUIT_MENU_ITEM_ID,
        format!("Quit {}", package.name),
        true,
        Some(QUIT_ACCELERATOR),
    )?;

    let application_menu = Submenu::with_items(
        handle,
        package.name.clone(),
        true,
        &[
            &PredefinedMenuItem::about(handle, None, Some(about))?,
            &PredefinedMenuItem::separator(handle)?,
            &command_menu_item(handle, &SETTINGS_ITEM)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::services(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::hide(handle, None)?,
            &PredefinedMenuItem::hide_others(handle, None)?,
            &PredefinedMenuItem::show_all(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &quit,
        ],
    )?;

    let file_menu = Submenu::with_items(
        handle,
        "File",
        true,
        &[
            &command_menu_item(handle, &OPEN_MEDIA_ITEM)?,
            &command_menu_item(handle, &SAVE_ITEM)?,
            &command_menu_item(handle, &SAVE_AS_ITEM)?,
            &command_menu_item(handle, &AUTOSAVES_ITEM)?,
            &command_menu_item(handle, &EXPORT_ITEM)?,
            &command_menu_item(handle, &EXPORT_FRAME_ITEM)?,
            &command_menu_item(handle, &RECOGNIZE_SPEECH_ITEM)?,
            &command_menu_item(handle, &SAVE_SUBTITLES_ITEM)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::close_window(handle, None)?,
        ],
    )?;

    let edit_menu = Submenu::with_items(
        handle,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(handle, None)?,
            &PredefinedMenuItem::redo(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::cut(handle, None)?,
            &PredefinedMenuItem::copy(handle, None)?,
            &PredefinedMenuItem::paste(handle, None)?,
            &PredefinedMenuItem::select_all(handle, None)?,
        ],
    )?;

    let view_menu = Submenu::with_items(
        handle,
        "View",
        true,
        &[&PredefinedMenuItem::fullscreen(handle, None)?],
    )?;

    let window_menu = Submenu::with_id_and_items(
        handle,
        WINDOW_SUBMENU_ID,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(handle, None)?,
            &PredefinedMenuItem::maximize(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::close_window(handle, None)?,
        ],
    )?;

    let help_menu = Submenu::with_id_and_items(handle, HELP_SUBMENU_ID, "Help", true, &[])?;

    Menu::with_items(
        handle,
        &[
            &application_menu,
            &file_menu,
            &edit_menu,
            &view_menu,
            &window_menu,
            &help_menu,
        ],
    )
}

/// Answers a menu event. The Quit item asks for an exit, which raises `ExitRequested`. The
/// Settings item opens the Settings window. Every other command item brings the main window
/// forward and sends it [`MENU_ACTION_EVENT`] with the name of its action.
///
/// A click and a key equivalent raise the same event, so this function cannot tell them apart.
/// It does not need to, because the frontend applies the same conditions to both.
pub fn handle_menu_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    let id = event.id().as_ref();
    if is_quit_item(id) {
        app.exit(0);
        return;
    }
    match menu_action_for(id) {
        Some(MenuAction::OpenSettingsWindow) => {
            crate::commands::settings_window::open_from_menu(app);
        }
        Some(MenuAction::Frontend(action)) => {
            // Best effort: an action that runs behind the Settings window still runs.
            if let Some(main) = app.get_webview_window(crate::MAIN_WINDOW_LABEL) {
                let _ = main.unminimize();
                let _ = main.set_focus();
            }
            // The event goes to the main window only, because its frontend runs the
            // commands. An event that cannot be sent loses one click or one key press. The
            // user can do it again, so the failure goes to the log only.
            if let Err(error) = app.emit_to(crate::MAIN_WINDOW_LABEL, MENU_ACTION_EVENT, action) {
                eprintln!("menu: the {action} action was not sent: {error}");
            }
        }
        None => {}
    }
}

/// True for the identifier of the Quit item.
fn is_quit_item(id: &str) -> bool {
    id == QUIT_MENU_ITEM_ID
}

/// The action of the command item with this identifier, or `None` for every other item.
fn menu_action_for(id: &str) -> Option<MenuAction> {
    COMMAND_ITEMS
        .iter()
        .find(|item| item.id == id)
        .map(|item| item.action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_quit_item_asks_for_an_exit() {
        assert!(is_quit_item(QUIT_MENU_ITEM_ID));
        // The predefined items carry identifiers that muda generates, and the submenus carry
        // the identifiers of tauri. None of them may end the application.
        assert!(!is_quit_item(WINDOW_SUBMENU_ID));
        assert!(!is_quit_item(HELP_SUBMENU_ID));
        assert!(!is_quit_item(""));
        assert!(!is_quit_item("quit"));
        // A command item runs a command of the frontend. It must not end the application.
        for item in COMMAND_ITEMS {
            assert!(!is_quit_item(item.id));
        }
    }

    #[test]
    fn each_command_item_sends_the_action_of_its_key() {
        // The names are the actions of the key table in `shortcutBindings.ts`, so the frontend
        // runs the same command for the item as for the key.
        assert_eq!(
            menu_action_for(OPEN_MEDIA_ITEM.id),
            Some(MenuAction::Frontend("openMedia"))
        );
        assert_eq!(
            menu_action_for(SAVE_ITEM.id),
            Some(MenuAction::Frontend("saveProject"))
        );
        assert_eq!(
            menu_action_for(SAVE_AS_ITEM.id),
            Some(MenuAction::Frontend("saveProjectAs"))
        );
        assert_eq!(
            menu_action_for(AUTOSAVES_ITEM.id),
            Some(MenuAction::Frontend("openAutosaves"))
        );
        assert_eq!(
            menu_action_for(EXPORT_ITEM.id),
            Some(MenuAction::Frontend("export"))
        );
        assert_eq!(
            menu_action_for(EXPORT_FRAME_ITEM.id),
            Some(MenuAction::Frontend("exportFrame"))
        );
        assert_eq!(
            menu_action_for(RECOGNIZE_SPEECH_ITEM.id),
            Some(MenuAction::Frontend("recognizeSpeech"))
        );
        assert_eq!(
            menu_action_for(SAVE_SUBTITLES_ITEM.id),
            Some(MenuAction::Frontend("saveSubtitles"))
        );
    }

    #[test]
    fn the_settings_item_opens_the_settings_window_and_sends_nothing() {
        // The frontend opens no Settings window for a menu event, so an `openSettings` action
        // would reach no handler.
        assert_eq!(
            menu_action_for(SETTINGS_ITEM.id),
            Some(MenuAction::OpenSettingsWindow)
        );
    }

    #[test]
    fn no_other_item_sends_an_action() {
        assert_eq!(menu_action_for(QUIT_MENU_ITEM_ID), None);
        assert_eq!(menu_action_for(WINDOW_SUBMENU_ID), None);
        assert_eq!(menu_action_for(HELP_SUBMENU_ID), None);
        assert_eq!(menu_action_for(""), None);
        // An action name is not an identifier.
        assert_eq!(menu_action_for("openMedia"), None);
    }

    #[test]
    fn the_command_items_are_distinct() {
        for (index, item) in COMMAND_ITEMS.iter().enumerate() {
            assert_ne!(item.id, QUIT_MENU_ITEM_ID);
            assert_ne!(item.accelerator, Some(QUIT_ACCELERATOR));
            for other in &COMMAND_ITEMS[index + 1..] {
                assert_ne!(item.id, other.id);
                assert_ne!(item.action, other.action);
                // Two items with no key do not share one.
                if item.accelerator.is_some() {
                    assert_ne!(item.accelerator, other.accelerator);
                }
            }
        }
    }

    #[test]
    fn the_accelerators_are_the_keys_of_adr_026() {
        // `primary` is Cmd on macOS, and `CmdOrCtrl` names it. The key table binds O, S, E and
        // the comma with `primary` and with no other modifier.
        assert_eq!(OPEN_MEDIA_ITEM.accelerator, Some("CmdOrCtrl+O"));
        assert_eq!(SAVE_ITEM.accelerator, Some("CmdOrCtrl+S"));
        assert_eq!(EXPORT_ITEM.accelerator, Some("CmdOrCtrl+E"));
        assert_eq!(SETTINGS_ITEM.accelerator, Some("CmdOrCtrl+,"));
        // ADR 069 binds S with `primary` and Shift.
        assert_eq!(EXPORT_FRAME_ITEM.accelerator, Some("CmdOrCtrl+Shift+S"));
        // ADR 072: Save As has no key. ADR 089: Autosaves has no key. ADR 085: Recognize Speech
        // and Save Subtitles have no key.
        assert_eq!(SAVE_AS_ITEM.accelerator, None);
        assert_eq!(AUTOSAVES_ITEM.accelerator, None);
        assert_eq!(RECOGNIZE_SPEECH_ITEM.accelerator, None);
        assert_eq!(SAVE_SUBTITLES_ITEM.accelerator, None);
    }

    #[test]
    fn the_labels_are_the_labels_of_the_title_bar_menu() {
        // `titleBar.menu.openMedia`, `titleBar.menu.save`, `titleBar.menu.saveAs`,
        // `titleBar.menu.autosaves`, `titleBar.menu.export`, `titleBar.menu.recognizeSpeech` and
        // `titleBar.menu.saveSubtitles` in `src/i18n/locales/en.ts`. The settings item has no title bar
        // entry, and its label is the standard one. Each label of an item that always opens a
        // window or a dialog ends in the ellipsis character (U+2026). Save opens the save dialog
        // only for a project with no file, so it has none.
        assert_eq!(OPEN_MEDIA_ITEM.label, "Open…");
        assert_eq!(SAVE_ITEM.label, "Save");
        assert_eq!(SAVE_AS_ITEM.label, "Save As…");
        assert_eq!(AUTOSAVES_ITEM.label, "Autosaves…");
        assert_eq!(EXPORT_ITEM.label, "Export…");
        assert_eq!(RECOGNIZE_SPEECH_ITEM.label, "Recognize Speech…");
        assert_eq!(SAVE_SUBTITLES_ITEM.label, "Save Subtitles…");
        assert_eq!(SETTINGS_ITEM.label, "Settings…");
        // `transport.action.exportFrame`, the name of the action in the transport bar.
        assert_eq!(EXPORT_FRAME_ITEM.label, "Export Frame…");
    }
}

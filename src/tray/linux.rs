use super::{Command, Menu};
use anyhow::Result;
use gpui_kit::Window;
use ksni::{
    blocking::{Handle, TrayMethods},
    menu::StandardItem,
};
use std::sync::mpsc;

struct Item {
    menu: Menu,
    actions: mpsc::Sender<Command>,
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "modelscope-manager".into()
    }
    fn title(&self) -> String {
        "ModelScope Manager".into()
    }
    fn icon_name(&self) -> String {
        "folder-remote".into()
    }
    fn activate(&mut self, _: i32, _: i32) {
        let _ = self.actions.send(Command::Restore);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let item = |label: &str, action| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |this: &mut Self| {
                    let _ = this.actions.send(action);
                }),
                ..Default::default()
            }
            .into()
        };
        vec![
            item("ModelScope Manager", Command::Restore),
            StandardItem {
                label: self.menu.speed_label(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            item(self.menu.gateway_label(), Command::Gateway),
            ksni::MenuItem::Separator,
            item(if self.menu.en { "Exit" } else { "退出" }, Command::Exit),
        ]
    }
}

pub(super) struct Icon {
    handle: Option<Handle<Item>>,
    actions: mpsc::Receiver<Command>,
}

impl Icon {
    pub(super) fn install(_: &Window) -> Result<Self> {
        let (actions, rx) = mpsc::channel();
        // Desktops without a StatusNotifier host keep the window in the task switcher.
        let handle = Item {
            menu: Menu::default(),
            actions,
        }
        .spawn()
        .ok();
        Ok(Self {
            handle,
            actions: rx,
        })
    }

    pub(super) fn update(&self, menu: Menu) -> Option<Command> {
        let handle = self.handle.as_ref()?;
        if handle.update(|item| item.menu = menu).is_none() {
            return Some(Command::Unavailable);
        }
        self.actions.try_recv().ok()
    }

    pub(super) fn hide(&self, _: bool) -> Result<()> {
        Ok(())
    }
    pub(super) fn restore(&self, w: &Window) {
        w.activate_window();
    }
}

pub(super) fn auxiliary(w: &Window, show: bool) -> bool {
    if show {
        w.activate_window();
    } else {
        w.minimize_window();
    }
    true
}

//! The webview never supplies a path. Both dialogs and their results are
//! scoped to a single transport and, for incoming files, one local offer.
use crate::{
    protocol::{Permission, Shortcut},
    tools::{Command, Snapshot},
    Controller,
};
use serde::Deserialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    SendFile,
    AcceptFile { id: u64 },
    CancelFile { id: u64 },
    Audio { enabled: bool },
    Muted { enabled: bool },
    AllowSwitch { enabled: bool },
    Display { index: u8 },
    RevokeControl {},
    RevokeClipboard {},
    Shortcut { id: Shortcut },
}

#[tauri::command]
pub fn session_tools(service: State<Controller>) -> Option<Snapshot> {
    service.tools.snapshot()
}

#[tauri::command]
pub async fn session_action(app: AppHandle, token: String, action: Action) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || run(app, token, action))
        .await
        .map_err(|_| "无法完成本次操作")?
}

fn run(app: AppHandle, token: String, action: Action) -> Result<(), String> {
    let service = app.state::<Controller>();
    let bus = &service.tools;
    let ep = bus.endpoint(&token)?;
    let confirm = match action {
        Action::Audio { enabled: true } if ep.state.host => {
            Some("将这台电脑的系统声音共享给对方？".into())
        }
        Action::AllowSwitch { enabled: true } if ep.state.host => {
            Some("允许对方在本次会话中查看并切换其他屏幕？".into())
        }
        Action::Display { index } if ep.state.host => {
            Some(format!("改为共享屏幕 {}？", u16::from(index) + 1))
        }
        _ => None,
    };
    let needs_dialog =
        confirm.is_some() || matches!(action, Action::SendFile | Action::AcceptFile { .. });
    let _guard = needs_dialog.then(|| bus.pause(&ep)).transpose()?;
    if let Some(text) = confirm {
        if !app
            .dialog()
            .message(text)
            .title("IrisDesk")
            .buttons(MessageDialogButtons::OkCancelCustom(
                "允许".into(),
                "取消".into(),
            ))
            .blocking_show()
        {
            return Ok(());
        }
    }
    let command = match action {
        Action::Shortcut { id } => return ep.shortcut(id),
        Action::RevokeControl {} => return bus.revoke(&token, Permission::Control),
        Action::RevokeClipboard {} => return bus.revoke(&token, Permission::Clipboard),
        Action::SendFile => {
            let Some(path) = app
                .dialog()
                .file()
                .set_title("发送文件")
                .blocking_pick_file()
            else {
                return Ok(());
            };
            Command::Send(path.into_path().map_err(|_| "请选择本地文件")?)
        }
        Action::AcceptFile { id } => {
            let offer = ep
                .state
                .file
                .as_ref()
                .filter(|s| s.incoming && s.id == id && s.phase == "offered")
                .ok_or("这份文件已失效")?;
            let Some(path) = app
                .dialog()
                .file()
                .set_title("接收文件")
                .set_file_name(&offer.name)
                .blocking_save_file()
            else {
                return Ok(());
            };
            Command::Accept(id, path.into_path().map_err(|_| "请选择本地保存位置")?)
        }
        Action::CancelFile { id } => Command::Cancel(id),
        Action::Audio { enabled } => Command::Audio(enabled),
        Action::Muted { enabled } => Command::Muted(enabled),
        Action::AllowSwitch { enabled } => Command::AllowSwitch(enabled),
        Action::Display { index } => Command::Display(index),
    };
    ep.send(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::value::{Error, MapDeserializer};

    fn parse(fields: &[(&str, &str)]) -> Result<Action, Error> {
        Action::deserialize(MapDeserializer::new(fields.iter().copied()))
    }

    #[test]
    fn ipc_accepts_only_named_shortcuts_and_one_way_revocation() {
        assert!(matches!(
            parse(&[("kind", "revokeControl")]),
            Ok(Action::RevokeControl {})
        ));
        assert!(matches!(
            parse(&[("kind", "revokeClipboard")]),
            Ok(Action::RevokeClipboard {})
        ));
        assert!(matches!(
            parse(&[("kind", "shortcut"), ("id", "taskManager")]),
            Ok(Action::Shortcut {
                id: Shortcut::TaskManager
            })
        ));
        assert!(parse(&[("kind", "revokeControl"), ("enabled", "true")]).is_err());
        assert!(parse(&[("kind", "grantControl")]).is_err());
        assert!(parse(&[("kind", "shortcut"), ("id", "ctrlAltDel")]).is_err());
        assert!(parse(&[("kind", "shortcut"), ("id", "search"), ("keys", "raw")]).is_err());
    }
}

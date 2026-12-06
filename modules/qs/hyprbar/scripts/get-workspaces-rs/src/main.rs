use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{exit, Command};
use std::time::SystemTime;

#[derive(Serialize)]
struct WorkspaceOut {
    id: i32,
    name: String,
    windows: i32,
    active: bool,
    occupied: bool,
    dummy: bool,
}

#[derive(Deserialize)]
struct WsRef {
    #[serde(default)]
    name: String,
    #[serde(default)]
    id: i32,
}

#[derive(Deserialize)]
struct HyprWorkspace {
    // special workspaces have no id in new Hyprland
    #[serde(default)]
    id: Option<i32>,
    name: String,
    #[serde(default)]
    windows: i32,
}

#[derive(Deserialize)]
struct HyprMonitor {
    #[serde(default)]
    focused: bool,
    #[serde(rename = "activeWorkspace")]
    active_workspace: WsRef,
    #[serde(rename = "specialWorkspace", default)]
    special_workspace: Option<WsRef>,
}

fn find_signature() -> Option<String> {
    let runtime_dir: String = env::var("XDG_RUNTIME_DIR").ok()?;
    let hypr_dir: PathBuf = PathBuf::from(runtime_dir).join("hypr");

    if let Ok(sig) = env::var("HYPRLAND_INSTANCE_SIGNATURE") {
        if hypr_dir.join(&sig).exists() {
            return Some(sig);
        }
    }

    // env stale (hyprland restarted): pick newest instance dir
    let mut newest: Option<(SystemTime, String)> = None;
    for entry in fs::read_dir(&hypr_dir).ok()?.flatten() {
        let modified: SystemTime = match entry.metadata().and_then(|m| m.modified()) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let name: String = entry.file_name().to_string_lossy().to_string();
        if newest.as_ref().map_or(true, |(t, _)| modified > *t) {
            newest = Some((modified, name));
        }
    }
    newest.map(|(_, name)| name)
}

fn hyprctl_json<T: for<'de> Deserialize<'de>>(sig: &str, what: &str) -> Result<T, String> {
    let out = Command::new("hyprctl")
        .args(["-i", sig, "-j", what])
        .output()
        .map_err(|e| format!("hyprctl spawn failed: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "hyprctl {what} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }

    serde_json::from_slice(&out.stdout).map_err(|e| {
        format!(
            "parse {what} failed: {e}\nraw: {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().collect();
    if args.len() != 4 {
        return Err(format!(
            "Usage: {} <group_name> <dynamic_visibility 0/1> <reversed 0/1>",
            args[0]
        ));
    }

    let group_name: String = args[1].to_lowercase();
    let dynamic_visibility: bool = args[2] == "1";
    let reversed: bool = args[3] == "1";

    let sig: String = find_signature().ok_or("no hyprland instance found")?;
    let all_workspaces: Vec<HyprWorkspace> = hyprctl_json(&sig, "workspaces")?;
    let all_monitors: Vec<HyprMonitor> = hyprctl_json(&sig, "monitors")?;

    let active_ws_id: i32 = all_monitors
        .iter()
        .find(|m| m.focused)
        .map(|m| m.active_workspace.id)
        .unwrap_or(-1);

    let visible_workspace_ids: Vec<i32> = all_monitors
        .iter()
        .map(|m| m.active_workspace.id)
        .collect();

    let active_special_names: Vec<String> = all_monitors
        .iter()
        .filter_map(|m| m.special_workspace.as_ref())
        .filter(|s| !s.name.is_empty())
        .map(|s| s.name.clone())
        .collect();

    let mut output_list: Vec<WorkspaceOut> = Vec::new();

    match group_name.as_str() {
        "left" | "right" => {
            let (min_range, max_range): (i32, i32) = if group_name == "left" {
                (1, 5)
            } else {
                (6, 10)
            };
            let range = min_range..=max_range;

            let min_occupied_in_group: i32 = all_workspaces
                .iter()
                .filter(|w| w.windows > 0)
                .filter_map(|w| w.id)
                .filter(|id| range.contains(id))
                .min()
                .unwrap_or(max_range + 1);

            let monitor_visible_in_group: i32 = visible_workspace_ids
                .iter()
                .filter(|&&id| range.contains(&id))
                .min()
                .copied()
                .unwrap_or(max_range + 1);

            let visibility_threshold: i32 = min_occupied_in_group.min(monitor_visible_in_group);

            for id in range {
                let windows: i32 = all_workspaces
                    .iter()
                    .find(|w| w.id == Some(id))
                    .map(|w| w.windows)
                    .unwrap_or(0);

                let is_active: bool = id == active_ws_id;
                let is_visible: bool = visible_workspace_ids.contains(&id);
                let is_occupied: bool = windows > 0;

                if !dynamic_visibility
                    || id >= visibility_threshold
                    || is_occupied
                    || is_visible
                {
                    output_list.push(WorkspaceOut {
                        id,
                        name: id.to_string(),
                        windows,
                        active: is_active,
                        occupied: is_occupied,
                        dummy: !is_visible && !is_occupied,
                    });
                }
            }
        }
        "special" => {
            let specials = all_workspaces
                .iter()
                .filter(|w| w.name.starts_with("special:"));

            for (index, ws) in specials.enumerate() {
                // no id in new Hyprland → fake negative id. Key on name in QML.
                let fallback_id: i32 = -1 - index as i32;
                output_list.push(WorkspaceOut {
                    id: ws.id.unwrap_or(fallback_id),
                    name: ws.name.replace("special:", ""),
                    windows: ws.windows,
                    active: active_special_names.contains(&ws.name),
                    occupied: ws.windows > 0,
                    dummy: false,
                });
            }
        }
        _ => {}
    }

    if reversed {
        output_list.reverse();
    }

    let json: String = serde_json::to_string(&output_list).map_err(|e| e.to_string())?;
    println!("{json}");
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("workspace-widget: {e}");
        exit(1);
    }
}

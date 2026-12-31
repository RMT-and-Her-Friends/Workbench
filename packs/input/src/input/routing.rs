//! The effective route is fixed before the first action. A requested backend
//! is never retried through a different device or a more intrusive mode.
use super::*;
use serde::Serialize;
use serde_json::Map;
use std::{fs, path::Path, sync::LazyLock};

const INVALID: &str = "请检查 rmt-input.json 中的前后台设置、默认输入方式和设备编号。";
const MISMATCH: &str = "前后台模式与输入后端不兼容。后台仅支持 window_message，不会切换到前台。";

#[derive(Debug, Default, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    #[default]
    Foreground,
    Background,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Backend {
    Auto,
    #[default]
    #[serde(rename = "sendinput")]
    SendInput,
    WindowsEvent,
    WindowMessage,
    Ahi,
    Viiper,
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Devices {
    keyboard: Option<i32>,
    mouse: Option<i32>,
}

impl Devices {
    fn profile(self) -> String {
        format!(
            "K{}-M{}",
            self.keyboard.unwrap_or_default(),
            self.mouse.unwrap_or_default()
        )
    }
    fn supports(self, name: &str) -> bool {
        match name {
            "press_key" | "key_chord" => self.keyboard.is_some(),
            "input_sequence" => true,
            "type_text" | "input_track" => false,
            _ => self.mouse.is_some(),
        }
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Settings {
    mode: Mode,
    foreground_backend: Backend,
    ahi: Option<Devices>,
    ahi_devices: Vec<Devices>,
    viiper: bool,
}

fn load(path: &Path) -> Result<Settings, String> {
    if !path.is_absolute() {
        return Err(INVALID.into());
    }
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
        _ => return Err(INVALID.into()),
    };
    if !meta.is_file() || meta.len() > 16 * 1024 {
        return Err(INVALID.into());
    }
    let data = fs::read(path).map_err(|_| INVALID)?;
    let cfg: Settings = serde_json::from_slice(&data).map_err(|_| INVALID)?;
    cfg.validate()?;
    Ok(cfg)
}

pub(super) fn settings() -> Result<Settings, String> {
    static CONFIG: LazyLock<Result<Settings, String>> =
        LazyLock::new(|| match std::env::var_os("RMT_INPUT_CONFIG") {
            Some(p) => load(Path::new(&p)),
            None => Ok(Settings::default()),
        });
    CONFIG.clone()
}

impl Settings {
    fn validate(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for d in self.ahi.iter().chain(&self.ahi_devices) {
            if !seen.insert(d.profile())
                || (d.keyboard.is_none() && d.mouse.is_none())
                || d.keyboard.is_some_and(|n| !(1..=10).contains(&n))
                || d.mouse.is_some_and(|n| !(11..=20).contains(&n))
            {
                return Err(INVALID.into());
            }
        }
        if matches!(
            self.foreground_backend,
            Backend::Auto | Backend::WindowMessage
        ) || !self.allowed(self.foreground_backend)
        {
            return Err(INVALID.into());
        }
        Ok(())
    }

    fn allowed(&self, b: Backend) -> bool {
        match b {
            Backend::Ahi => self.ahi.is_some(),
            Backend::Viiper => self.viiper,
            _ => true,
        }
    }

    pub(super) fn resolve(&self, args: &mut Map<String, Value>) -> Result<Route, String> {
        let mode = args
            .remove("mode")
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| BAD)?
            .unwrap_or(self.mode);
        let requested = args
            .remove("backend")
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| BAD)?
            .unwrap_or(Backend::Auto);
        let backend = match (mode, requested) {
            (Mode::Foreground, Backend::Auto) => self.foreground_backend,
            (Mode::Background, Backend::Auto | Backend::WindowMessage) => Backend::WindowMessage,
            (Mode::Background, _) | (Mode::Foreground, Backend::WindowMessage) => {
                return Err(MISMATCH.into());
            }
            (Mode::Foreground, b) => b,
        };
        let devices = if let Some(profile) = args.remove("ahi_profile") {
            if requested != Backend::Ahi {
                return Err("选择设备组合时必须明确使用前台 AHI 输入。".into());
            }
            let profile = profile.as_str().ok_or(BAD)?;
            Some(
                self.ahi_devices
                    .iter()
                    .copied()
                    .find(|d| d.profile() == profile)
                    .ok_or("本机未启用指定的 AHI 设备组合，请重新核对。")?,
            )
        } else {
            self.ahi
        };
        if !(self.allowed(backend) || backend == Backend::Ahi && devices.is_some()) {
            return Err("可选驱动未在本机 rmt-input.json 中启用。".into());
        }
        Ok(Route { backend, devices })
    }
}

pub(super) fn describe(schema: &mut Value, name: &str) {
    let cfg = match settings() {
        Ok(cfg) => cfg,
        Err(reason) => {
            schema["description"] = json!(reason);
            return;
        }
    };
    let mut backends = vec![Backend::Auto, Backend::SendInput];
    let track = name == "input_track";
    if !matches!(name, "key_chord" | "input_track") {
        backends.push(Backend::WindowMessage);
    }
    if !track && name != "type_text" {
        backends.push(Backend::WindowsEvent);
        let profiles: Vec<_> = cfg
            .ahi_devices
            .iter()
            .filter(|d| d.supports(name))
            .map(|d| d.profile())
            .collect();
        if !profiles.is_empty() {
            schema["properties"]["ahi_profile"] = json!({"type":"string","enum":profiles,
                "description":"仅在明确指定 ahi 后端时选择本机允许的组合。K 为键盘，M 为鼠标，0 表示未配置。"});
        }
        if cfg.ahi.is_some_and(|d| d.supports(name)) || !profiles.is_empty() {
            backends.push(Backend::Ahi);
        }
        if cfg.viiper {
            backends.push(Backend::Viiper);
        }
    }
    let default = serde_json::to_value(cfg.foreground_backend).unwrap();
    let mut hint = format!(
        "自动选择时前台使用 {}，后台使用 window_message。失败时不会切换输入方式。",
        default.as_str().unwrap()
    );
    if name == "type_text" || name == "input_sequence" {
        hint.push_str("前台输入文本仅支持 sendinput。");
    }
    if name == "key_chord" {
        hint = format!(
            "前台组合键自动选择 {}，失败时不会切换输入方式。",
            default.as_str().unwrap()
        );
    }
    if backends.contains(&Backend::Ahi)
        && let Some(d) = cfg.ahi
    {
        if let Some(id) = d.keyboard {
            hint.push_str(&format!(" AHI 键盘 {id}。"));
        }
        if let Some(id) = d.mouse {
            hint.push_str(&format!(" AHI 鼠标 {id}。"));
        }
    }
    schema["properties"]["mode"] = json!({
        "type":"string","enum":["foreground","background"],"default":cfg.mode,
        "description":"foreground 操作真实键鼠。background 仅投递窗口消息，不能保证目标处理，不支持组合键。后台相对或平滑移动需先在同一序列中指定起点。"});
    if name == "key_chord" || track {
        let label = if track { "键鼠轨迹" } else { "组合键" };
        schema["properties"]["mode"] = json!({
            "type":"string","enum":["foreground"],"description":format!("{label}仅支持前台操作。")});
        if cfg.mode == Mode::Background {
            // Requiring an explicit mode prevents clients applying a default
            // that would take focus against the operator's preference.
            schema["required"]
                .as_array_mut()
                .unwrap()
                .push(json!("mode"));
        } else {
            schema["properties"]["mode"]["default"] = json!(cfg.mode);
        }
    }
    schema["properties"]["backend"] = json!({
        "type":"string","default":"auto","enum":backends,"description":hint});
    if track {
        let backend = &mut schema["properties"]["backend"];
        backend["description"] = json!("仅支持前台 sendinput，不会切换输入方式。");
        if cfg.foreground_backend != Backend::SendInput {
            backend.as_object_mut().unwrap().remove("default");
            backend["enum"] = json!(["sendinput"]);
            schema["required"]
                .as_array_mut()
                .unwrap()
                .push(json!("backend"));
        }
    }
}

// 工具只能选择本机明确列出的完整设备组合，不接受设备号、驱动路径或服务地址。
#[derive(Debug, Clone, Copy)]
pub(super) struct Route {
    backend: Backend,
    devices: Option<Devices>,
}

impl Route {
    pub(super) fn foreground(self) -> bool {
        self.backend != Backend::WindowMessage
    }

    pub(super) fn validate_track(self) -> Result<(), String> {
        if self.backend != Backend::SendInput {
            return Err("键鼠轨迹仅支持前台 sendinput，请明确选择前台和系统输入。".into());
        }
        Ok(())
    }

    pub(super) fn validate(self, steps: &[Step]) -> Result<(), String> {
        if !self.foreground() {
            return background::validate(steps);
        }
        if self.backend != Backend::SendInput
            && steps
                .iter()
                .any(|step| matches!(step, Step::TypeText { .. }))
        {
            return Err("前台 Unicode 文本仅支持 sendinput，请明确指定该后端。".into());
        }
        Ok(())
    }

    pub(super) fn open(self, steps: &[Step], c: &AtomicBool) -> Result<Session, String> {
        use native::Output;
        let output = match self.backend {
            Backend::WindowMessage => return Ok(Session::Background(background::Session::new())),
            Backend::SendInput => Output::SendInput,
            Backend::WindowsEvent => Output::WindowsEvent,
            Backend::Ahi => {
                let d = self.devices.ok_or(INVALID)?;
                Output::Ahi(ahi::Ahi::open(steps, d.keyboard, d.mouse)?)
            }
            Backend::Viiper => Output::Viiper(Box::new(viiper::Viiper::open(steps, c)?)),
            Backend::Auto => unreachable!("resolved before execution"),
        };
        Ok(Session::Foreground(output))
    }

    pub(super) fn receipt(self, value: &mut Value) {
        value["mode"] = json!(if self.foreground() {
            Mode::Foreground
        } else {
            Mode::Background
        });
        value["backend"] = json!(self.backend);
        if self.backend == Backend::Ahi
            && let Some(devices) = self.devices
        {
            value["ahi_profile"] = json!(devices.profile());
        }
        value["verified"] = json!(false);
        if !self.foreground() {
            value["delivery"] = json!("posted");
        }
    }
}

pub(super) enum Session {
    Foreground(native::Output),
    Background(background::Session),
}
impl Session {
    pub(super) fn run(&mut self, t: &Target, step: &Step, c: &AtomicBool) -> Result<Value, String> {
        match self {
            Self::Foreground(driver) => native::run(driver, t, step, c),
            Self::Background(window) => window.run(t, step, c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configured_pairs_are_selected_per_action_without_fallback() {
        let cfg: Settings = serde_json::from_value(json!({"ahi":{"keyboard":1,"mouse":11},
            "ahi_devices":[{"keyboard":2,"mouse":12},{"keyboard":3}],"viiper":true}))
        .unwrap();
        cfg.validate().unwrap();
        let pick = |args: Value| cfg.resolve(&mut args.as_object().unwrap().clone());
        let first = pick(json!({"backend":"ahi","ahi_profile":"K2-M12"}))
            .unwrap()
            .devices
            .unwrap();
        let second = pick(json!({"backend":"ahi","ahi_profile":"K3-M0"}))
            .unwrap()
            .devices
            .unwrap();
        assert_eq!((first.keyboard, first.mouse), (Some(2), Some(12)));
        assert_eq!((second.keyboard, second.mouse), (Some(3), None));
        assert_eq!(
            pick(json!({"backend":"ahi"}))
                .unwrap()
                .devices
                .unwrap()
                .keyboard,
            Some(1)
        );
        assert_eq!(
            pick(json!({"backend":"viiper"})).unwrap().backend,
            Backend::Viiper
        );
        for args in [
            json!({"backend":"ahi","ahi_profile":"K2-M11"}),
            json!({"backend":"viiper","ahi_profile":"K2-M12"}),
            json!({"ahi_profile":"K3-M0"}),
            json!({"backend":"ahi","ahi_profile":null}),
        ] {
            assert!(pick(args).is_err());
        }
    }

    #[test]
    fn mode_limits_driver_selection() {
        let cfg: Settings = serde_json::from_value(
            json!({"mode":"background","foreground_backend":"windows_event"}),
        )
        .unwrap();
        let resolve = |args: Value| {
            cfg.resolve(&mut args.as_object().unwrap().clone())
                .map(|r| r.backend)
        };
        assert_eq!(resolve(json!({})).unwrap(), Backend::WindowMessage);
        assert_eq!(
            resolve(json!({"mode":"foreground","backend":"auto"})).unwrap(),
            Backend::WindowsEvent
        );
        assert_eq!(
            resolve(json!({"mode":"foreground","backend":"sendinput"})).unwrap(),
            Backend::SendInput
        );
        for args in [
            json!({"mode":null}),
            json!({"backend":"sendinput"}),
            json!({"mode":"foreground","backend":"window_message"}),
            json!({"mode":"foreground","backend":"viiper"}),
            json!({"mode":"foreground","backend":"ahi"}),
        ] {
            assert!(resolve(args).is_err());
        }
    }
    #[test]
    fn invalid_driver_configuration_never_defaults_to_physical_input() {
        for value in [
            json!({"foreground_backend":"window_message"}),
            json!({"foreground_backend":"ahi"}),
            json!({"ahi":{"keyboard":12}}),
            json!({"ahi":{"mouse":10}}),
            json!({"foreground_backend":"viiper"}),
        ] {
            assert!(
                serde_json::from_value::<Settings>(value)
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
    }
}

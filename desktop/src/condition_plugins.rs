//! 示例原生插件。事件返回可比较的快照，条件返回布尔值。
use crate::conditions::{Registry, text};
use serde_json::json;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;

pub fn register(registry: &mut Registry) {
    registry.register(json!({"id":"keyboard.lock","label":"锁定键已开启","hint":"锁定键","options":["CapsLock","NumLock","ScrollLock"]}),|_,n|{
        let key=match text(n)?{"CapsLock"=>20,"NumLock"=>144,"ScrollLock"=>145,_=>return Err("请选择锁定键".into())};
        Ok(json!(unsafe{GetKeyState(key)} & 1 != 0))
    });
    registry.register(json!({"id":"clock.period","label":"时钟跨过时间段","event":true,"hint":"每段秒数","min":1,"max":86400}),|_,n|{
        let seconds=text(n)?.parse::<u64>().ok().filter(|v|(1..=86400).contains(v)).ok_or("时间段应为 1 至 86400 秒")?;
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?;
        Ok(json!(now.as_secs()/seconds))
    });
}

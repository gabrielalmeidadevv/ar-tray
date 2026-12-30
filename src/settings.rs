//! settings.json, the Windows startup entry and the tray tooltip text.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::platform;
use crate::shell::APP_NAME;

fn read(file: &Path) -> Value {
    fs::read(file).ok().and_then(|json| serde_json::from_slice(&json).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

pub fn autostart_enabled(file: &Path) -> bool {
    read(file)["autostart"].as_bool().unwrap_or(true)
}

/// Also rewritten on every start, so the entry follows the exe if it moves.
pub fn set_autostart(file: &Path, enabled: bool, demo: bool) {
    let mut settings = read(file);
    settings["autostart"] = json!(enabled);
    if let Err(error) = fs::write(file, settings.to_string()) {
        eprintln!("não deu para salvar os ajustes: {error}");
    }
    if demo {
        return;
    }
    let result = std::env::current_exe().map_err(|error| error.to_string());
    if let Err(error) = result.and_then(|exe| platform::set_autostart(APP_NAME, &exe, enabled)) {
        eprintln!("{error}");
    }
}

/// Whether to control the unit over the home network first, with SmartThings as the fallback.
/// On by default: the app looks for the air conditioner on the network before asking for the account.
pub fn local_enabled(file: &Path) -> bool {
    read(file)["local"]["ligado"].as_bool().unwrap_or(true)
}

pub fn set_local_enabled(file: &Path, enabled: bool) {
    let mut settings = read(file);
    if !settings["local"].is_object() {
        settings["local"] = json!({});
    }
    settings["local"]["ligado"] = json!(enabled);
    if let Err(error) = fs::write(file, settings.to_string()) {
        eprintln!("não deu para salvar o controle local: {error}");
    }
}

/// Whether to turn the display off again each time the unit starts. The unit does not keep that
/// setting across power cycles, unlike the beep. Off by default.
pub fn keep_display_off(file: &Path) -> bool {
    read(file)["manterDisplayApagado"].as_bool().unwrap_or(false)
}

pub fn set_keep_display_off(file: &Path, enabled: bool) {
    let mut settings = read(file);
    settings["manterDisplayApagado"] = json!(enabled);
    if let Err(error) = fs::write(file, settings.to_string()) {
        eprintln!("não deu para salvar o display apagado: {error}");
    }
}

/// The unit's address on the network, as "host:porta", once one was found and chosen.
pub fn local_addr(file: &Path) -> Option<String> {
    read(file)["local"]["endereco"].as_str().map(str::to_owned)
}

pub fn set_local_addr(file: &Path, addr: Option<&str>) {
    let mut settings = read(file);
    if !settings["local"].is_object() {
        settings["local"] = json!({});
    }
    settings["local"]["endereco"] = addr.map_or(Value::Null, |text| json!(text));
    if let Err(error) = fs::write(file, settings.to_string()) {
        eprintln!("não deu para salvar o endereço do ar: {error}");
    }
}

/// A typical Brazilian residential price with taxes, until the user sets theirs.
const DEFAULT_TARIFF: f64 = 0.90;

pub fn tariff(file: &Path) -> f64 {
    read(file)["tarifaKwh"].as_f64().filter(|price| *price > 0.0).unwrap_or(DEFAULT_TARIFF)
}

pub fn set_tariff(file: &Path, price: f64) {
    let mut settings = read(file);
    settings["tarifaKwh"] = json!((price * 100.0).round() / 100.0);
    if let Err(error) = fs::write(file, settings.to_string()) {
        eprintln!("não deu para salvar o preço do kWh: {error}");
    }
}

/// One day's recorded energy use, for the Consumo history list.
#[derive(Clone, Debug, PartialEq)]
pub struct DayUse {
    pub label: String,
    pub kwh: f64,
}

/// Energy used this month, the day counting started ("dd/mm"), and recent daily use.
#[derive(Clone, Debug, PartialEq)]
pub struct MonthUse {
    pub kwh: f64,
    pub since: String,
    pub days: Vec<DayUse>,
}

fn days_in_month(year: u16, month: u16) -> u16 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 { 29 } else { 28 },
        _ => 30,
    }
}

fn previous_day((year, month, day): (u16, u16, u16)) -> (u16, u16, u16) {
    if day > 1 {
        (year, month, day - 1)
    } else if month > 1 {
        (year, month - 1, days_in_month(year, month - 1))
    } else {
        (year - 1, 12, 31)
    }
}

fn day_key((year, month, day): (u16, u16, u16)) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

fn recent_days(record: &Value, today: (u16, u16, u16)) -> Vec<DayUse> {
    let Some(map) = record["dias"].as_object() else { return Vec::new() };
    let today_k = day_key(today);
    let yesterday_k = day_key(previous_day(today));
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort_unstable();
    keys.into_iter()
        .rev()
        .take(5)
        .filter_map(|key| {
            let entry = &map[key];
            let start = entry["inicio"].as_f64()?;
            let end = entry["fim"].as_f64()?;
            let label = if *key == today_k {
                "Hoje".to_owned()
            } else if *key == yesterday_k {
                "Ontem".to_owned()
            } else {
                let mut parts = key.split('-');
                let _y = parts.next()?;
                let m = parts.next()?;
                let d = parts.next()?;
                format!("{d}/{m}")
            };
            Some(DayUse { label, kwh: ((end - start).max(0.0) * 10.0).round() / 10.0 })
        })
        .collect()
}

/// SmartThings only reports the unit's lifetime energy, so the reading at the start of each month
/// and each day is kept to show this month's use and recent daily cost history.
///
/// The last reading is kept too: a new month or day starts from where the previous one ended, so
/// use while the app was closed at the turn of the day/month still counts.
pub fn track_month(file: &Path, device: &str, total_kwh: f64, today: (u16, u16, u16)) -> MonthUse {
    let (year, month, day) = today;
    let key = format!("{year:04}-{month:02}");
    let previous = if month == 1 { format!("{:04}-12", year - 1) } else { format!("{year:04}-{:02}", month - 1) };
    let today_k = day_key(today);
    let yesterday_k = day_key(previous_day(today));
    let mut settings = read(file);
    let record = settings["energia"].clone();
    let same_unit = record["aparelho"] == device;
    let mut changed = false;

    let mut dias = if same_unit {
        record["dias"].as_object().cloned().unwrap_or_default()
    } else {
        serde_json::Map::new()
    };
    let mut meses = if same_unit {
        record["meses"].as_object().cloned().unwrap_or_default()
    } else {
        serde_json::Map::new()
    };

    let current = record["mes"] == key.as_str() && same_unit && record["inicioKwh"].as_f64().is_some_and(|start| start <= total_kwh);
    if !current {
        // Archive the finished month before rolling over.
        if same_unit
            && let (Some(prev_mes), Some(prev_start), Some(prev_end)) = (
                record["mes"].as_str(),
                record["inicioKwh"].as_f64(),
                record["ultimaKwh"].as_f64(),
            )
            && prev_mes != key
            && prev_end >= prev_start
        {
            let used = ((prev_end - prev_start) * 10.0).round() / 10.0;
            meses.insert(prev_mes.to_owned(), json!(used));
            while meses.len() > 12 {
                if let Some(oldest) = meses.keys().min().cloned() {
                    meses.remove(&oldest);
                }
            }
        }
        let carried = record["ultimaKwh"].as_f64().filter(|last| same_unit && record["ultimaMes"] == previous.as_str() && *last <= total_kwh);
        let (start, since) = match carried {
            Some(last) => (last, format!("01/{month:02}")),
            None => (total_kwh, format!("{day:02}/{month:02}")),
        };
        settings["energia"] = json!({ "mes": key, "aparelho": device, "inicioKwh": start, "desde": since });
        changed = true;
    }

    // Track today's energy window; carry over from yesterday's last reading when available.
    let day_start = match dias.get(&today_k).and_then(|e| e["inicio"].as_f64()).filter(|start| *start <= total_kwh) {
        Some(existing) => existing,
        None => dias
            .get(&yesterday_k)
            .and_then(|e| e["fim"].as_f64())
            .filter(|last| *last <= total_kwh)
            .unwrap_or(total_kwh),
    };
    let day_entry = json!({ "inicio": day_start, "fim": total_kwh });
    if dias.get(&today_k) != Some(&day_entry) {
        dias.insert(today_k, day_entry);
        while dias.len() > 31 {
            if let Some(oldest) = dias.keys().min().cloned() {
                dias.remove(&oldest);
            }
        }
        changed = true;
    }

    if settings["energia"]["ultimaKwh"].as_f64() != Some(total_kwh) || settings["energia"]["ultimaMes"] != key.as_str() {
        settings["energia"]["ultimaKwh"] = json!(total_kwh);
        settings["energia"]["ultimaMes"] = json!(key);
        changed = true;
    }
    if changed {
        settings["energia"]["dias"] = Value::Object(dias);
        if !meses.is_empty() {
            settings["energia"]["meses"] = Value::Object(meses);
        }
        if let Err(error) = fs::write(file, settings.to_string()) {
            eprintln!("não deu para salvar o consumo do mês: {error}");
        }
    }
    let record = &settings["energia"];
    MonthUse {
        kwh: (total_kwh - record["inicioKwh"].as_f64().unwrap_or(total_kwh)).max(0.0),
        since: record["desde"].as_str().unwrap_or("").to_owned(),
        days: recent_days(record, today),
    }
}

/// Sets this month from the kWh the SmartThings app shows, preserving daily/monthly history.
pub fn set_month_used(file: &Path, device: &str, total_kwh: f64, used_kwh: f64, today: (u16, u16, u16)) -> MonthUse {
    let (year, month, _) = today;
    let key = format!("{year:04}-{month:02}");
    let mut settings = read(file);
    let start = ((total_kwh - used_kwh.max(0.0)).max(0.0) * 10.0).round() / 10.0;
    let same_unit = settings["energia"]["aparelho"] == device;
    let dias = if same_unit { settings["energia"]["dias"].clone() } else { json!({}) };
    let meses = if same_unit { settings["energia"]["meses"].clone() } else { Value::Null };
    settings["energia"] = json!({
        "mes": key,
        "aparelho": device,
        "inicioKwh": start,
        "desde": format!("01/{month:02}"),
        "ultimaKwh": total_kwh,
        "ultimaMes": format!("{year:04}-{month:02}"),
        "dias": dias,
    });
    if meses.is_object() {
        settings["energia"]["meses"] = meses;
    }
    if let Err(error) = fs::write(file, settings.to_string()) {
        eprintln!("não deu para salvar o consumo do mês: {error}");
    }
    MonthUse {
        kwh: total_kwh - start,
        since: format!("01/{month:02}"),
        days: recent_days(&settings["energia"], today),
    }
}

fn shown(value: &Value) -> String {
    match value {
        Value::Null => "-".into(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The tray tooltip for a bridge view.
pub fn tooltip_for(view: &Value) -> String {
    match view["account"].as_str() {
        Some("signedOut" | "signingIn") => return format!("{APP_NAME}\nConecte sua conta Samsung"),
        Some("choosing") => return format!("{APP_NAME}\nEscolha o ar-condicionado"),
        Some("noDevice") => return format!("{APP_NAME}\nNenhum ar-condicionado na conta"),
        _ => {}
    }
    let device = &view["device"];
    if !device.is_object() {
        return APP_NAME.into();
    }
    let name = device["nome"].as_str().unwrap_or("Ar-condicionado");
    let power = if device["ligado"] == true {
        match device["potencia"].as_f64() {
            Some(watts) => format!("ligado, {} °C ({} W)", shown(&device["temp"]), watts.round() as i64),
            None => format!("ligado, {} °C", shown(&device["temp"])),
        }
    } else {
        "desligado".into()
    };
    let mut room = format!("Sala: {} °C, umidade {}%", shown(&device["ambiente"]), shown(&device["umidade"]));
    if device["externa"].is_number() {
        room.push_str(&format!(", fora {} °C", shown(&device["externa"])));
    }
    format!("{name}: {power}\n{room}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_this_month_from_the_first_reading() {
        let file = std::env::temp_dir().join(format!("ar-tray-teste-{}.json", std::process::id()));
        let _ = fs::remove_file(&file);
        let first = track_month(&file, "a", 300.0, (2026, 10, 11));
        assert_eq!((first.kwh, first.since.as_str()), (0.0, "11/10"));
        let later = track_month(&file, "a", 312.5, (2026, 10, 20));
        assert_eq!((later.kwh, later.since.as_str()), (12.5, "11/10"));
        // The app opens only on the 3rd; November still starts from the last October reading.
        let next_month = track_month(&file, "a", 320.0, (2026, 11, 3));
        assert_eq!((next_month.kwh, next_month.since.as_str()), (7.5, "01/11"));
        // After a month with no reading at all, counting starts at the first one seen.
        let skipped = track_month(&file, "a", 400.0, (2027, 1, 9));
        assert_eq!((skipped.kwh, skipped.since.as_str()), (0.0, "09/01"));
        let other_unit = track_month(&file, "b", 50.0, (2026, 11, 2));
        assert_eq!(other_unit.kwh, 0.0);
        // Set from the SmartThings app, then counting goes on from there.
        let set = set_month_used(&file, "b", 50.0, 12.0, (2026, 11, 2));
        assert_eq!((set.kwh, set.since.as_str()), (12.0, "01/11"));
        let after = track_month(&file, "b", 53.0, (2026, 11, 3));
        assert_eq!((after.kwh, after.since.as_str()), (15.0, "01/11"));
        assert_eq!(after.days, vec![DayUse { label: "Hoje".into(), kwh: 3.0 }, DayUse { label: "Ontem".into(), kwh: 0.0 }]);
        assert_eq!(tariff(&file), DEFAULT_TARIFF);
        set_tariff(&file, 1.234);
        assert_eq!(tariff(&file), 1.23);
        let _ = fs::remove_file(&file);
    }

    #[test]
    fn tooltip_shows_dashes_for_missing_readings() {
        let view = json!({ "account": "ready", "device": { "nome": "Ar da sala", "ligado": true, "temp": 23, "ambiente": 27 } });
        assert_eq!(tooltip_for(&view), "Ar da sala: ligado, 23 °C\nSala: 27 °C, umidade -%");
        let with_outdoor = json!({ "account": "ready", "device": { "nome": "Ar da sala", "ligado": true, "temp": 23, "ambiente": 27, "umidade": 58, "externa": 39, "potencia": 238 } });
        assert_eq!(tooltip_for(&with_outdoor), "Ar da sala: ligado, 23 °C (238 W)\nSala: 27 °C, umidade 58%, fora 39 °C");
        assert_eq!(tooltip_for(&Value::Null), APP_NAME);
        assert_eq!(tooltip_for(&json!({ "account": "signedOut" })), "Painel do Ar\nConecte sua conta Samsung");
    }
}

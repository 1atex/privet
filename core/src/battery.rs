//! On-demand snapshot. No background polling and no contents of the IORegistry in logs.
use anyhow::{Context, Result};
use idevice::{IdeviceService, diagnostics_relay::DiagnosticsRelayClient};
use std::time::Duration;
use tokio::time::timeout;

fn value(data: &plist::Dictionary, key: &str) -> Option<i64> {
    let n = if let Some((group, field)) = key.split_once('.') {
        data.get(group)?.as_dictionary()?.get(field)?
    } else {
        data.get(key)?
    };
    n.as_signed_integer()
        .or_else(|| n.as_unsigned_integer().map(|n| n as i64))
        .or_else(|| n.as_boolean().map(i64::from))
        .or_else(|| n.as_real().map(|n| n.round() as i64))
}
fn format_sample(data: &plist::Dictionary, temp: Option<i64>) -> String {
    let mut parts = Vec::new();
    if let Some(t) = temp.filter(|t| (-5000..=10000).contains(t)) {
        parts.push(format!("{:.1} °C", t as f64 / 100.));
    }
    let get = |key| value(data, key);
    let power = (get("ExternalConnected"), get("IsCharging"));
    if matches!(power, (Some(1), _) | (_, Some(1))) {
        parts.push("Питание".to_string());
    } else if power == (Some(0), Some(0))
        && let Some(mw) = get("BatteryData.BatteryPower")
            .or_else(|| get("PowerTelemetryData.BatteryPower"))
            .or_else(|| Some(get("Amperage")?.checked_mul(get("Voltage")?)? / 1000))
        && mw <= 0
    {
        parts.push(format!("{:.2} Вт", mw as f64 / -1000.));
    }
    if let Some(percent) = get("CurrentCapacity").filter(|p| (0..=100).contains(p)) {
        parts.push(format!("{percent}%"));
    }
    if parts.is_empty() {
        "Нет данных батареи".into()
    } else {
        parts.join(" · ").replace('.', ",")
    }
}
pub async fn snapshot() -> Result<String> {
    let p = crate::device::find().await?;
    let _heartbeat = crate::device::keep_alive(&p).await?;
    let mut relay = DiagnosticsRelayClient::connect(&p).await?;
    let data = relay
        .ioregistry(None, None, Some("AppleSmartBattery"))
        .await?
        .context("No battery")?;
    let temp = if let Some(t) = value(&data, "Temperature") {
        Some(t)
    } else {
        relay
            .ioregistry(None, None, Some("AppleSmartBatteryPack"))
            .await
            .ok()
            .flatten()
            .and_then(|b| value(&b, "BatteryData.Temperature"))
    };
    Ok(format_sample(&data, temp))
}
pub fn measure() -> String {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return "Диагностика недоступна".into();
    };
    rt.block_on(async {
        timeout(Duration::from_secs(14), snapshot())
            .await
            .ok()
            .and_then(Result::ok)
    })
    .unwrap_or_else(|| "Нет данных батареи".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_discharge_only() {
        let mut data = plist::Dictionary::new();
        data.insert("CurrentCapacity".into(), 53.into());
        data.insert("Amperage".into(), (-601).into());
        data.insert("Voltage".into(), 3888.into());
        assert_eq!(format_sample(&data, Some(99999)), "53%");
        data.insert("ExternalConnected".into(), false.into());
        data.insert("IsCharging".into(), false.into());
        assert_eq!(format_sample(&data, Some(3629)), "36,3 °C · 2,34 Вт · 53%");
        data.insert("ExternalConnected".into(), true.into());
        assert_eq!(format_sample(&data, None), "Питание · 53%");
        data.insert("CurrentCapacity".into(), 255.into());
        assert_eq!(format_sample(&data, None), "Питание");
    }
}

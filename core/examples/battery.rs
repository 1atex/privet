//! Read a trusted iPhone's battery via Wi-Fi without creating a CoreDevice tunnel.
//! cargo run --release --example battery -- [seconds]  (default 210, 0 for one reading)
//! CSV units: percent, centidegrees Celsius, mV, mA, mAh and mW. Discharge is negative.
//! A blank field denotes an unavailable metric. iOS may cache values for several samples.
use anyhow::{Result, ensure};
use idevice::{IdeviceService, diagnostics_relay::DiagnosticsRelayClient};
use std::{env, io::Write, time::Duration};
use tokio::time::{Instant, sleep_until, timeout};

fn number(dict: &plist::Dictionary, key: &str) -> Option<i64> {
    let v = if let Some((group, field)) = key.split_once('.') {
        dict.get(group)?.as_dictionary()?.get(field)?
    } else {
        dict.get(key)?
    };
    v.as_boolean()
        .map(i64::from)
        .or_else(|| v.as_signed_integer())
        .or_else(|| v.as_unsigned_integer().map(|n| n as i64))
        .or_else(|| v.as_real().map(|v| v.round() as i64))
}

async fn collect(seconds: u64) -> Result<()> {
    let provider = privet_core::device::find().await?;
    let _heartbeat = privet_core::device::keep_alive(&provider).await?;
    let mut relay = DiagnosticsRelayClient::connect(&provider).await?;
    let start = Instant::now();
    let fields = [
        "CurrentCapacity",
        "Temperature",
        "Voltage",
        "Amperage",
        "InstantAmperage",
        "BatteryData.AppleRawCurrentCapacity",
        "BatteryData.AppleRawMaxCapacity",
        "BatteryData.NominalChargeCapacity",
        "ExternalConnected",
        "IsCharging",
        "BatteryData.BatteryPower",
        "PowerTelemetryData.BatteryPower",
    ];
    println!("seconds,{}", fields.join(","));
    let mut received = false;
    for i in 0..=seconds.div_ceil(5) {
        sleep_until(start + Duration::from_secs((i * 5).min(seconds))).await;
        let response = timeout(
            Duration::from_secs(4),
            relay.ioregistry(None, None, Some("AppleSmartBattery")),
        )
        .await;
        let Ok(Ok(Some(mut values))) = response else {
            relay = DiagnosticsRelayClient::connect(&provider).await?;
            continue;
        };
        // On recent iOS releases temperature (centidegrees Celsius) moved to the pack.
        if number(&values, "Temperature").is_none() {
            match timeout(
                Duration::from_secs(3),
                relay.ioregistry(None, None, Some("AppleSmartBatteryPack")),
            )
            .await
            {
                Ok(Ok(Some(pack))) => {
                    if let Some(temp) = number(&pack, "BatteryData.Temperature") {
                        values.insert("Temperature".into(), temp.into());
                    }
                }
                Ok(Ok(None)) => {}
                // A late reply must not be interpreted as the next AppleSmartBattery sample.
                _ => relay = DiagnosticsRelayClient::connect(&provider).await?,
            }
        }
        received = true;
        let vals = fields
            .iter()
            .map(|key| {
                number(&values, key)
                    .map(|n| n.to_string())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        println!("{:.2},{}", start.elapsed().as_secs_f64(), vals.join(","));
        std::io::stdout().flush()?;
    }
    ensure!(received);
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = env::args_os().skip(1);
    let seconds = args
        .next()
        .map_or(Some(210), |arg| arg.to_str()?.parse::<u64>().ok());
    let Some(seconds) = seconds.filter(|s| *s <= 86400 && args.next().is_none()) else {
        eprintln!("Usage: battery [seconds, 0..86400]");
        std::process::exit(2);
    };
    if !matches!(
        timeout(Duration::from_secs(seconds + 30), collect(seconds)).await,
        Ok(Ok(()))
    ) {
        eprintln!("Battery diagnostics unavailable");
        std::process::exit(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_and_wrapped_discharge() {
        let mut d = plist::Dictionary::new();
        d.insert("Amperage".into(), (-601i64).into());
        let mut nested = plist::Dictionary::new();
        nested.insert("BatteryPower".into(), ((-2336i64) as u64).into());
        d.insert("BatteryData".into(), nested.into());
        assert_eq!(number(&d, "Amperage"), Some(-601));
        assert_eq!(number(&d, "BatteryData.BatteryPower"), Some(-2336));
        assert_eq!(number(&d, "BatteryData.Temperature"), None);
    }
    #[test]
    fn only_numbers_and_flags() {
        let mut d = plist::Dictionary::new();
        d.insert("IsCharging".into(), false.into());
        d.insert("Temperature".into(), "unavailable".into());
        assert_eq!(number(&d, "IsCharging"), Some(0));
        assert_eq!(number(&d, "Temperature"), None);
    }
}

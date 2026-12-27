//! Offline comparison of CSV captures from the battery example.
use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
};

// battery.rs schedules readings 5 s apart. Do not interpolate a missed reading.
const GAP: f64 = 7.5;

#[derive(Clone, Copy)]
struct Sample {
    seconds: f64,
    external: Option<bool>,
    watts: Option<f64>,
    celsius: Option<f64>,
}

fn sample(header: &[String], row: &str) -> Result<Sample> {
    let fields = row.split(',').collect::<Vec<_>>();
    ensure!(fields.len() == header.len(), "Неверное число полей");
    let field = |key: &str| {
        header
            .iter()
            .position(|s| s == key)
            .map(|i| fields[i])
            .filter(|s| !s.is_empty())
    };
    let number = |key| field(key).map(str::parse::<i64>).transpose();
    let seconds = field("seconds").context("Нет времени")?.parse::<f64>()?;
    ensure!((0.0..=86430.0).contains(&seconds), "Недопустимое время");
    let current = number("Amperage")?;
    let voltage = number("Voltage")?.filter(|&v| v > 0);
    let watts = number("BatteryData.BatteryPower")?
        .or(number("PowerTelemetryData.BatteryPower")?)
        .map(|mw| mw as f64 / -1000.0)
        .or_else(|| Some(current? as f64 * voltage? as f64 / -1e6));
    let external = match (number("ExternalConnected")?, number("IsCharging")?) {
        (Some(1), _) | (_, Some(1)) => Some(true),
        (Some(0), Some(0))
            if watts.is_none_or(|w| w >= 0.0) && current.is_none_or(|ma| ma <= 0) =>
        {
            Some(false)
        }
        _ => None,
    };
    Ok(Sample {
        seconds,
        external,
        watts,
        celsius: number("Temperature")?.map(|t| t as f64 / 100.0),
    })
}

#[derive(Default)]
struct Metric {
    integral: f64,
    duration: f64,
}

impl Metric {
    fn add(&mut self, dt: f64, left: Option<f64>, right: Option<f64>) {
        if let (Some(a), Some(b)) = (left, right) {
            self.integral += (a + b) * 0.5 * dt;
            self.duration += dt;
        }
    }

    fn mean(&self) -> Option<f64> {
        (self.duration > 0.0).then(|| self.integral / self.duration)
    }
}

#[derive(Default)]
struct Report {
    span: f64,
    gaps: u32,
    gap_time: f64,
    external: f64,
    unknown: f64,
    power: Metric,
    temperature: Metric,
}

impl Report {
    fn add(&mut self, a: Sample, b: Sample) -> Result<()> {
        let dt = b.seconds - a.seconds;
        ensure!(dt > 0.0, "Время должно строго возрастать");
        self.span += dt;
        if dt > GAP {
            self.gaps += 1;
            self.gap_time += dt;
        } else if a.external == Some(true) || b.external == Some(true) {
            self.external += dt;
        } else if a.external.is_none() || b.external.is_none() {
            self.unknown += dt;
        } else {
            self.power.add(dt, a.watts, b.watts);
            self.temperature.add(dt, a.celsius, b.celsius);
        }
        Ok(())
    }

    fn print(&self, base: Option<&Self>) {
        println!(
            "  Всего {:.2} с. Разрывов {} ({:.2} с), внешнее питание {:.2} с, неопределённое питание {:.2} с.",
            self.span, self.gaps, self.gap_time, self.external, self.unknown
        );
        let coverage = |m: &Metric| {
            format!(
                "{:.2} с ({:.1}%)",
                m.duration,
                100.0 * m.duration / self.span
            )
        };
        if let Some(w) = self.power.mean() {
            print!(
                "  {:.3} Вт, {:.4} Вт·ч за {}",
                w,
                self.power.integral / 3600.0,
                coverage(&self.power)
            );
            if let Some(first) = base.and_then(|r| r.power.mean()) {
                print!(", к первому {:+.3} Вт", w - first);
                if first > 0.0 {
                    print!(" ({:+.1}%)", (w - first) * 100.0 / first);
                }
            }
            println!();
        } else {
            println!("  Нет пригодных интервалов мощности.");
        }
        if let Some(t) = self.temperature.mean() {
            print!(
                "  Средняя температура {:.2} °C за {}",
                t,
                coverage(&self.temperature)
            );
            if let Some(first) = base.and_then(|r| r.temperature.mean()) {
                print!(", к первому {:+.2} °C", t - first);
            }
            println!();
        } else {
            println!("  Нет пригодных интервалов температуры.");
        }
    }
}

fn analyze(mut input: impl BufRead) -> Result<Report> {
    let mut report = Report::default();
    let mut previous = None;
    let mut header = Vec::new();
    let mut bytes = Vec::new();
    let mut wide = false;
    for line in 1.. {
        bytes.clear();
        if input.by_ref().take(8193).read_until(b'\n', &mut bytes)? == 0 {
            break;
        }
        ensure!(bytes.len() <= 8192, "Слишком длинная строка {line}");
        if line == 1 && bytes.starts_with(&[0xff, 0xfe]) {
            wide = true;
            bytes.drain(..2);
        }
        // Windows PowerShell redirects stdout as UTF-16LE. CSV content is ASCII.
        if wide {
            if bytes.last() == Some(&b'\n') {
                let mut tail = [0];
                input.read_exact(&mut tail)?;
                bytes.push(tail[0]);
            }
            ensure!(
                bytes.len().is_multiple_of(2) && bytes.iter().skip(1).step_by(2).all(|&b| b == 0),
                "Неверный UTF-16LE в строке {line}"
            );
            for i in 0..bytes.len() / 2 {
                bytes[i] = bytes[2 * i];
            }
            bytes.truncate(bytes.len() / 2);
        }
        let row = std::str::from_utf8(&bytes)?.trim_end();
        if line == 1 {
            header = row
                .trim_start_matches('\u{feff}')
                .split(',')
                .map(str::to_owned)
                .collect();
            for key in ["seconds", "ExternalConnected", "IsCharging"] {
                ensure!(header.iter().any(|s| s == key), "Нет столбца {key}");
            }
            ensure!(
                header
                    .iter()
                    .enumerate()
                    .all(|(i, s)| !header[..i].contains(s)),
                "Повтор столбца"
            );
            continue;
        }
        if row.is_empty() {
            continue;
        }
        let next = sample(&header, row).with_context(|| format!("Строка {line}"))?;
        if let Some(last) = previous {
            report
                .add(last, next)
                .with_context(|| format!("Строка {line}"))?;
        }
        previous = Some(next);
    }
    ensure!(report.span > 0.0, "Нужны хотя бы два замера");
    Ok(report)
}

fn main() -> Result<()> {
    let mut base = None;
    let mut complete = true;
    for path in env::args_os().skip(1).map(PathBuf::from) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        println!("{name}");
        let report = analyze(BufReader::new(File::open(&path)?))?;
        report.print(base.as_ref());
        complete &= report.power.mean().is_some();
        base.get_or_insert(report);
    }
    ensure!(base.is_some(), "compare <база.csv> [другой.csv ...]");
    ensure!(complete, "Часть файлов не позволяет оценить мощность");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str =
        "seconds,ExternalConnected,IsCharging,BatteryData.BatteryPower,Temperature\n";

    fn read(rows: &str) -> Result<Report> {
        analyze(format!("{HEADER}{rows}").as_bytes())
    }

    #[test]
    fn integrates_unequal_intervals() {
        let r = read("0.1,0,0,-1000,3000\n2.1,0,0,-3000,3200\n7.1,0,0,-3000,3200").unwrap();
        assert_eq!(r.power.mean(), Some(19.0 / 7.0));
        assert_eq!(r.temperature.mean(), Some(222.0 / 7.0));
    }

    #[test]
    fn excludes_both_sides_of_external_and_uncertain_readings() {
        for flags in ["1,0,-100", "0,1,-100", ",0,-100", "0,0,100"] {
            let r = read(&format!(
                "0,0,0,-1000,3000\n5,{flags},4200\n10,0,0,-1000,3000\n15,0,0,-1000,3000"
            ))
            .unwrap();
            assert_eq!(r.external + r.unknown, 10.0);
            assert_eq!(r.power.duration, 5.0);
            assert_eq!(r.temperature.mean(), Some(30.0));
        }
    }

    #[test]
    fn reports_gaps_and_missing_values_separately() {
        let r = read("0,0,0,-1000,3200\n5,0,0,-1000,\n20,0,0,,3200\n25,0,0,-4000,3000").unwrap();
        assert_eq!((r.span, r.gaps, r.gap_time), (25.0, 1, 15.0));
        assert_eq!(r.power.duration, 5.0);
        assert_eq!(r.temperature.duration, 5.0);
        assert_eq!(r.power.mean(), Some(1.0));
        assert_eq!(r.temperature.mean(), Some(31.0));
    }

    #[test]
    fn powershell_encoding_and_fallbacks() {
        let csv = "\u{feff}seconds,Temperature,Voltage,Amperage,ExternalConnected,IsCharging,BatteryData.BatteryPower,PowerTelemetryData.BatteryPower\r\n0,3000,4000,-500,0,0,-4000,-6000\r\n5,3100,4000,-500,0,0,,-3000\r\n10,3200,4000,-500,0,0,,";
        let wide = csv
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        for bytes in [csv.as_bytes(), wide.as_slice()] {
            let r = analyze(bytes).unwrap();
            assert_eq!(r.power.mean(), Some(3.0));
            assert_eq!(r.temperature.mean(), Some(31.0));
        }
    }

    #[test]
    fn invalid_or_missing_data_is_not_zero() {
        for rows in [
            "",
            "0,0,0,,\n",
            "5,0,0,,\n5,0,0,,",
            "0,0,0,,\nNaN,0,0,,",
            "0,0,0,,\n5,0",
        ] {
            assert!(read(rows).is_err());
        }
        let r = read("0,0,0,,\n5,0,0,,").unwrap();
        assert_eq!(r.power.mean(), None);
        assert_eq!(r.temperature.mean(), None);
    }
}

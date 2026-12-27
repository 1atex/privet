use anyhow::{Context, Result, bail};
use idevice::{
    IdeviceSocket,
    core_device::*,
    rsd::RsdHandshake,
    tcp::handle::{AdapterHandle, UdpSocketHandle},
};
use std::{
    path::PathBuf,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::{self, Duration, Instant},
};
use uuid::Uuid;
pub const WIDTH: usize = 640;
pub const HEIGHT: usize = 1392;
const ACTIVE_REPORT: Duration = Duration::from_millis(850);
const QUIET_REPORT: Duration = Duration::from_secs(3);

fn valid_rtcp(data: &[u8]) -> bool {
    // A receiver report or another control packet can be the only sign of a
    // healthy stream on a still display. Check framing, not just the type byte.
    data.len() >= 4
        && data[0] >> 6 == 2
        && is_rtcp(data)
        && (usize::from(u16::from_be_bytes([data[2], data[3]])) + 1) * 4 <= data.len()
}

// FFmpeg may keep consuming Annex-B data without producing any pixels. Count
// distinct, advancing RTP timestamps, not fragments or control packets. Reset
// on a quiet screen so a long pause between two pictures is never a stall.
#[derive(Default)]
struct DecodeProgress {
    timestamp: Option<u32>,
    last: Option<Instant>,
    since: Option<Instant>,
    pictures: u32,
    requested: bool,
}

impl DecodeProgress {
    fn observe(&mut self, ts: u32, now: Instant) {
        if self
            .last
            .is_some_and(|last| now - last >= Duration::from_secs(2))
        {
            *self = Self::default();
        }
        if self
            .timestamp
            .is_some_and(|prev| ts.wrapping_sub(prev) as i32 <= 0)
        {
            return;
        }
        self.timestamp = Some(ts);
        self.last = Some(now);
        self.since.get_or_insert(now);
        self.pictures = self.pictures.saturating_add(1);
    }

    fn needs_refresh(&mut self, now: Instant, decoded: bool) -> Result<bool> {
        if decoded
            || self
                .last
                .is_none_or(|last| now - last >= Duration::from_secs(2))
        {
            *self = Self::default();
            return Ok(false);
        }
        let wait = if self.requested { 5 } else { 3 };
        if self.pictures < 4
            || self
                .since
                .is_none_or(|t| now - t < Duration::from_secs(wait))
        {
            return Ok(false);
        }
        if self.requested {
            bail!("Декодер не выдаёт кадры после запроса ключевого кадра");
        }
        self.requested = true;
        self.pictures = 0;
        self.since = Some(now);
        Ok(true)
    }
}

fn timeout_seconds(value: &plist::Value) -> Option<u32> {
    if let Some(n) = value.as_unsigned_integer() {
        return n.try_into().ok();
    }
    // The same NSNumber may be represented as an XPC double (e.g. 20.0).
    let seconds = value.as_real()?;
    (seconds.fract() == 0. && (0.0..=u32::MAX as f64).contains(&seconds)).then_some(seconds as u32)
}

fn report_period(timeout_secs: Option<u32>, video_idle: Duration, refreshing: bool) -> Duration {
    // Keep at least six chances to deliver a receiver report before the
    // negotiated timeout. No assumption about devices that omit the timeout.
    if matches!(timeout_secs, Some(20..)) && !refreshing && video_idle >= Duration::from_secs(2) {
        QUIET_REPORT
    } else {
        ACTIVE_REPORT
    }
}
// Track holes in a rolling RTP window. Late packets repair the window without
// forcing a fresh full-screen encode. Coalesce bursts into one request per RR.
#[derive(Default)]
struct Recovery {
    latest: Option<u32>,
    missing: u64,
    lost: bool,
}
impl Recovery {
    fn receive(&mut self, seq: u16) -> u32 {
        let Some(prev) = self.latest else {
            self.latest = Some(seq.into());
            return seq.into();
        };
        let step = seq.wrapping_sub(prev as u16);
        match step {
            0 => return prev,
            1..=63 => {
                self.lost |= self.missing >> (64 - step) != 0;
                self.missing = (self.missing << step) | ((1u64 << step) - 2);
            }
            64..=32767 => {
                self.lost = true;
                self.missing = 0;
            }
            _ => {
                let back = (prev as u16).wrapping_sub(seq);
                if back < 64 {
                    self.missing &= !(1u64 << back);
                }
                return prev;
            }
        }
        // A late packet across rollover must neither move the reported head
        // backwards nor count a second 65536-packet cycle.
        let latest = prev.wrapping_add(step.into());
        self.latest = Some(latest);
        latest
    }
    fn needs_refresh(&mut self) -> bool {
        let gap = self.lost || self.missing != 0;
        self.lost = false;
        self.missing = 0;
        gap
    }
}
pub struct Media {
    socket: UdpSocketHandle,
    display: DisplayServiceClient<IdeviceSocket>,
    port: u16,
    local: u32,
    remote: u32,
    rtcp_timeout: Option<u32>,
}

impl Media {
    pub async fn start(ad: &mut AdapterHandle, rsd: &mut RsdHandshake) -> Result<Self> {
        Self::start_session(ad, rsd, Uuid::new_v4()).await
    }
    pub async fn start_session(
        ad: &mut AdapterHandle,
        rsd: &mut RsdHandshake,
        session_id: Uuid,
    ) -> Result<Self> {
        let socket = ad.bind_udp(0).await?;
        let mut display: DisplayServiceClient<IdeviceSocket> =
            rsd.connect(ad).await.context("DisplayService")?;
        let call = Uuid::new_v4();
        let local = call.as_u128() as u32;
        let endpoint = CallInfoBlob {
            client_version: 1,
            device_type: "Mac15,9".into(),
            framework_version: "2205.3.1".into(),
            os_version: "25F80".into(),
            ..Default::default()
        };
        let offer = build_screen_video_offer(&call.to_string(), &endpoint, local)?;
        let params = build_start_video_parameters(
            &ad.host_ip().to_string(),
            socket.local_port(),
            &ad.peer_ip().to_string(),
            0,
            offer,
            140,
            1,
            session_id,
        );
        let result = display
            .start_media_stream(params)
            .await
            .context("Запуск видеопотока")?;
        let config = result
            .as_dictionary()
            .and_then(|r| r.get("connection"))
            .and_then(|v| v.as_dictionary())
            .and_then(|r| r.get("streamConfig"))
            .and_then(|s| s.as_dictionary());
        let num = |key: &str| {
            config
                .and_then(|m| m.get(key))
                .and_then(|v| v.as_unsigned_integer())
                .and_then(|v| u32::try_from(v).ok())
        };
        let port = num("SourcePort").unwrap_or(0) as u16;
        println!("Stream negotiated, RTCP: {}", port != 0);
        Ok(Self {
            socket,
            display,
            port,
            local: num("RemoteSSRC").unwrap_or(local),
            remote: num("LocalSSRC").unwrap_or_default(),
            rtcp_timeout: config
                .and_then(|cfg| cfg.get("RTCPTimeoutInterval"))
                .and_then(timeout_seconds),
        })
    }
    pub async fn stop(&mut self) {
        let _ = time::timeout(Duration::from_secs(2), self.display.stop_media_stream()).await;
    }
    async fn pump(
        &mut self,
        mut stdin: tokio::process::ChildStdin,
        decoded: &AtomicBool,
    ) -> Result<()> {
        let mut hevc = HevcDepacketizer::new();
        let mut report = ReportBlock {
            source_ssrc: self.remote,
            ..Default::default()
        };
        let mut tick = time::interval(ACTIVE_REPORT);
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut sr = None;
        let mut fir_seq = 0u8;
        let mut recovery = Recovery::default();
        let mut progress = DecodeProgress::default();
        let mut started = false;
        let mut last_packet = Instant::now();
        let mut last_video = last_packet;
        let mut quiet_since = None;
        loop {
            tokio::select! {
                _=tick.tick()=>{
                    if last_packet.elapsed()>Duration::from_secs(25){bail!("Поток остановлен")}
                    if self.port==0 {continue}
                    if let Some(t)=sr {report.dlsr=Instant::now().duration_since(t).as_secs_f32().mul_add(65536.,0.) as u32;}
                    let lost = recovery.needs_refresh();
                    let output = decoded.swap(false, Ordering::Relaxed);
                    started |= output;
                    let stalled = started && progress.needs_refresh(Instant::now(), output)?;
                    let refresh = !hevc.has_parameter_sets() || lost || stalled;
                    let msg=if refresh {
                        fir_seq=fir_seq.wrapping_add(1);
                        build_keyframe_request(self.local,"Privet",report.source_ssrc,&[report],fir_seq)
                    } else{build_liveness(self.local,"Privet",&[report])};
                    // The tunnel adapter acknowledges sends via a oneshot. A
                    // stuck adapter must not disable every subsequent timeout.
                    time::timeout(Duration::from_secs(5), self.socket.send_to(self.port,msg))
                        .await.context("Нет ответа туннеля RTCP")??;
                    let period=report_period(self.rtcp_timeout,last_video.elapsed(),refresh);
                    quiet_since=(period==QUIET_REPORT).then(Instant::now);
                    if quiet_since.is_some() {tick.reset_after(period);}
                }
                pkt=self.socket.recv()=>{
                    let pkt=pkt?;
                    if valid_rtcp(&pkt.data){
                        if self.port==0 { self.port=pkt.source_port; }
                        last_packet=Instant::now();
                        if let Some(s)=SenderReport::parse_first(&pkt.data){
                            report.lsr=s.ntp_middle;
                            sr=Some(last_packet);
                        }
                        continue;
                    }
                    let Some(r)=RtpPacket::parse(&pkt.data) else { continue };
                    if r.payload_type!=100 || r.payload.len()<2 {continue}
                    if self.port==0 { self.port=pkt.source_port; }
                    last_packet=Instant::now();
                    last_video=last_packet;
                    if started { progress.observe(r.timestamp, last_video); }
                    if let Some(previous) = quiet_since.take() {
                        tick.reset_at((previous + ACTIVE_REPORT).max(last_video));
                    }
                    report.source_ssrc=r.ssrc;
                    report.highest_seq = recovery.receive(r.sequence_number);
                    hevc.push(r.sequence_number,r.timestamp,r.payload);
                    let buf=hevc.take_output();
                    if !buf.is_empty(){
                        // A stalled decoder can otherwise hold this future
                        // forever, skipping packet timeouts and stream teardown.
                        time::timeout(Duration::from_secs(8), stdin.write_all(&buf))
                            .await.context("Нет ответа видеодекодера")??;
                    }
                }
            }
        }
    }
    pub async fn frames(&mut self, mut emit: impl FnMut(Vec<u8>)) -> Result<()> {
        let installed =
            PathBuf::from(r"C:\ProgramData\chocolatey\lib\ffmpeg\tools\ffmpeg\bin\ffmpeg.exe");
        let ffmpeg = std::env::var_os("PRIVET_FFMPEG")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if installed.exists() {
                    installed
                } else {
                    PathBuf::from("ffmpeg.exe")
                }
            });
        // CreateProcess can block on Windows. The session must still be able
        // to process a pause and stop the phone while FFmpeg is starting.
        let mut decoder = tokio::task::spawn_blocking(move || {
            Command::new(ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-probesize",
                    "32",
                    "-analyzeduration",
                    "0",
                    "-flags",
                    "low_delay",
                    "-threads",
                    "3",
                    "-thread_type",
                    "slice",
                    "-f",
                    "hevc",
                    "-i",
                    "pipe:0",
                    "-an",
                    "-vf",
                    &format!("scale={WIDTH}:{HEIGHT}:flags=fast_bilinear"),
                    "-fps_mode",
                    "passthrough",
                    "-pix_fmt",
                    "bgra",
                    "-f",
                    "rawvideo",
                    "pipe:1",
                ])
                .creation_flags(0x08000000)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
        })
        .await?
        .context("Требуется ffmpeg.exe")?;
        let input = decoder.stdin.take().unwrap();
        let mut output = decoder.stdout.take().unwrap();
        let decoded = AtomicBool::new(false);
        tokio::select! {
            result=self.pump(input, &decoded)=>result,
            result=async{
                loop{
                    let mut pixels=vec![0;WIDTH*HEIGHT*4];
                    output.read_exact(&mut pixels).await.context("Декодирование HEVC")?;
                    decoded.store(true, Ordering::Relaxed);
                    emit(pixels);
                }
            }=>result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_only_stream_is_alive_but_truncated_packets_are_not() {
        assert!(valid_rtcp(&[0x80, 201, 0, 1, 0, 0, 0, 1]));
        assert!(!valid_rtcp(&[0x80, 201]));
        assert!(!valid_rtcp(&[0x80, 201, 0, 1]));
        assert!(!valid_rtcp(&[0x40, 201, 0, 0]));
    }

    #[test]
    fn stalled_decode_requests_one_refresh_before_restarting() {
        let start = Instant::now();
        let mut p = DecodeProgress::default();
        for i in 0..=8 {
            let now = start + Duration::from_secs(i);
            p.observe((u32::MAX - 2).wrapping_add(i as u32), now);
            let action = p.needs_refresh(now, false);
            if i == 8 {
                assert!(action.is_err());
            } else {
                assert_eq!(action.unwrap(), i == 3);
            }
        }
    }

    #[test]
    fn static_screen_fragmented_frames_and_decoder_recovery() {
        let start = Instant::now();
        let mut p = DecodeProgress::default();
        for i in 0..=3 {
            let now = start + Duration::from_secs(i);
            p.observe(i as u32, now);
            assert_eq!(p.needs_refresh(now, false).unwrap(), i == 3);
        }
        assert!(
            !p.needs_refresh(start + Duration::from_secs(4), true)
                .unwrap()
        );
        for i in 5..200 {
            let now = start + Duration::from_secs(i);
            if i < 50 || i % 20 == 0 {
                p.observe(10, now);
                p.observe(9, now);
            }
            assert!(!p.needs_refresh(now, false).unwrap());
        }
    }
    #[test]
    fn idle_feedback_requires_explicit_timeout_and_a_healthy_stream() {
        assert_eq!(timeout_seconds(&20u64.into()), Some(20));
        assert_eq!(timeout_seconds(&plist::Value::Real(20.0)), Some(20));
        assert_eq!(timeout_seconds(&plist::Value::Real(19.9)), None);
        assert_eq!(timeout_seconds(&plist::Value::Real(f64::NAN)), None);
        let idle = Duration::from_secs(20);
        assert_eq!(report_period(Some(20), idle, false), QUIET_REPORT);
        assert_eq!(report_period(None, idle, false), ACTIVE_REPORT);
        assert_eq!(report_period(Some(10), idle, false), ACTIVE_REPORT);
        assert_eq!(report_period(Some(20), idle, true), ACTIVE_REPORT);
        assert_eq!(
            report_period(Some(20), Duration::ZERO, false),
            ACTIVE_REPORT
        );
    }
    #[test]
    fn out_of_order_packet_cannot_inflate_extended_sequence() {
        let mut r = Recovery::default();
        assert_eq!(r.receive(65534), 65534);
        assert_eq!(r.receive(0), 65536);
        assert_eq!(r.receive(65535), 65536);
        assert_eq!(r.receive(1), 65537);
        assert_eq!(r.receive(0), 65537);
        assert!(!r.needs_refresh());
    }
    #[test]
    fn quiet_on_contiguous_and_reordered_video() {
        let mut r = Recovery::default();
        for n in [65534, 0, 65535, 1, 1, 3, 2, 4] {
            r.receive(n);
        }
        for _ in 0..100 {
            assert!(!r.needs_refresh());
        }
    }
    #[test]
    fn refresh_only_after_loss() {
        let mut r = Recovery::default();
        for n in [2, 3, 6, 9] {
            r.receive(n);
        }
        assert!(r.needs_refresh());
        assert!(!r.needs_refresh());
        for n in 12..100 {
            r.receive(n);
        }
        assert!(r.needs_refresh());
        assert!(!r.needs_refresh());
    }
}

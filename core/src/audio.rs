//! One optional CoreDeviceSystemAudio receiver on the existing display tunnel.
//! Drop this object to disconnect it. Only Media::stop should issue "stopAll".
use anyhow::{Context, Result, bail, ensure};
use idevice::{
    IdeviceSocket,
    core_device::*,
    rsd::RsdHandshake,
    tcp::handle::{AdapterHandle, UdpSocketHandle},
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use std::{env, path::PathBuf, process::Stdio, sync::mpsc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::{self, Duration, Instant},
};
use uuid::Uuid;

pub struct Audio {
    _display: DisplayServiceClient<IdeviceSocket>,
    socket: UdpSocketHandle,
    port: u16,
    local: u32,
    remote: u32,
    backend: Backend,
}

fn system_output(connection: &plist::Dictionary) -> bool {
    connection
        .get("source")
        .and_then(plist::Value::as_dictionary)
        .is_some_and(|s| s.len() == 1 && s.contains_key("audioSystemOutput"))
}
/// Explicit opt-in test only. Decode audio to a counter, never speakers or a file.
pub async fn check_output() -> Result<()> {
    ensure!(env::var("PRIVET_AUDIO_CHECK").as_deref() == Ok("1"));
    let p = crate::device::find().await?;
    let (mut ad, mut rsd, _session) = crate::device::open(&p).await?;
    let id = Uuid::new_v4();
    let mut audio = Audio::start(&mut ad, &mut rsd, id).await?;
    let mut video = crate::media::Media::start_session(&mut ad, &mut rsd, id).await?;
    println!("System output active");
    let result = tokio::select! {
        r=audio.play()=>r,
        r=video.frames(drop)=>r,
        _=time::sleep(Duration::from_secs(30))=>Ok(())
    };
    drop(audio);
    video.stop().await;
    result
}

impl Audio {
    pub(crate) fn output_status(&self) -> &'static str {
        match self.backend.output {
            Output::Windows(..) => "System audio connected · WASAPI",
            Output::Count => "System audio connected · check",
            Output::Ffplay => "System audio connected · ffplay",
        }
    }

    pub async fn start(
        ad: &mut AdapterHandle,
        rsd: &mut RsdHandshake,
        session_id: Uuid,
    ) -> Result<Self> {
        let socket = ad.bind_udp(0).await?;
        let mut display: DisplayServiceClient<IdeviceSocket> = rsd.connect(ad).await?;
        let call = Uuid::new_v4();
        let endpoint = CallInfoBlob {
            client_version: 1,
            device_type: "Mac15,9".into(),
            framework_version: "2205.3.1".into(),
            os_version: "25F80".into(),
            ..Default::default()
        };
        // Mode 6 and direction=output. No recording endpoints, no fallback to another source.
        let offer = build_screen_audio_offer(&call.to_string(), &endpoint)?;
        let params = build_start_audio_parameters(
            &ad.host_ip().to_string(),
            socket.local_port(),
            &ad.peer_ip().to_string(),
            0,
            offer,
            140,
            session_id,
        );
        // Get the decoder and output ready before iOS starts sending packets.
        let backend = Backend::open().await?;
        let answer = display
            .start_media_stream(params)
            .await
            .context("Запуск системного звука")?;
        let connection = answer
            .as_dictionary()
            .and_then(|d| d.get("connection"))
            .and_then(plist::Value::as_dictionary)
            .context("Нет параметров аудиопотока")?;
        ensure!(
            system_output(connection),
            "iPhone не подтвердил источник системного звука"
        );
        let cfg = connection
            .get("streamConfig")
            .and_then(plist::Value::as_dictionary)
            .context("Нет параметров кодека")?;
        let number = |name: &str| {
            cfg.get(name)
                .and_then(plist::Value::as_unsigned_integer)
                .and_then(|n| u32::try_from(n).ok())
        };
        ensure!(
            number("RxPayloadType") == Some(101) && number("AudioStreamMode") == Some(8),
            "Неподдерживаемый формат звука iPhone"
        );
        let port = number("SourcePort")
            .and_then(|n| u16::try_from(n).ok())
            .filter(|p| *p != 0)
            .context("Нет порта RTCP")?;
        let local = number("RemoteSSRC").context("Нет SSRC приёмника")?;
        let remote = number("LocalSSRC").context("Нет SSRC iPhone")?;
        Ok(Self {
            _display: display,
            socket,
            port,
            local,
            remote,
            backend,
        })
    }

    pub async fn play(&mut self) -> Result<()> {
        let result = self.stream().await;
        if !matches!(self.backend.output, Output::Windows(..)) {
            return result;
        }
        // A device can disappear during a session. Keep the existing RTP
        // connection and retry once using the original ffplay pipeline.
        self.backend = Backend::legacy().await?;
        self.stream().await
    }

    async fn stream(&mut self) -> Result<()> {
        let player = &mut self.backend.player;
        let mut input = player.stdin.take().context("Нет канала звука")?;
        input.write_all(HEADER).await?;
        let output = player.stdout.take();
        tokio::select! {
            result=receive(&mut self.socket, self.port, self.local, self.remote, input)=>result,
            result=self.backend.output.consume(output)=>result,
            _=player.wait()=>bail!("Проигрыватель завершён"),
        }
    }
}

const SAMPLES: u32 = 480;
type Block = [u8; SAMPLES as usize * 4]; // 10 ms, signed 16-bit stereo

struct Backend {
    player: Child,
    output: Output,
}

const BACKLOG: usize = 12;
#[derive(Default)]
struct Playout {
    written: AtomicU64,
    gaps: AtomicU64,
    full: AtomicU64,
}

enum Output {
    Count,
    Windows(mpsc::SyncSender<Block>, Arc<Playout>),
    Ffplay,
}

impl Backend {
    async fn spawn(pcm: bool) -> Result<Child> {
        // Windows process creation can be slow. Never block the HID/video loop.
        Ok(tokio::task::spawn_blocking(move || decoder(pcm).spawn()).await??)
    }

    async fn legacy() -> Result<Self> {
        Ok(Self {
            player: Self::spawn(false)
                .await
                .context("Требуется ffplay.exe из FFmpeg")?,
            output: Output::Ffplay,
        })
    }

    async fn open() -> Result<Self> {
        if env::var("PRIVET_AUDIO_CHECK").as_deref() == Ok("1") {
            return Ok(Self {
                player: Self::spawn(true).await?,
                output: Output::Count,
            });
        }
        if env::var_os("PRIVET_FFPLAY").is_some()
            || env::var("PRIVET_AUDIO_BACKEND").as_deref() == Ok("ffplay")
        {
            return Self::legacy().await;
        }
        let (tx, rx) = mpsc::sync_channel(BACKLOG);
        let stats = Arc::new(Playout::default());
        let counters = stats.clone();
        let (ready, opened) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || {
            // All COM objects are created, used and released on this thread.
            if let Ok(mut device) = Render::open() {
                if ready.send(()).is_err() {
                    return;
                }
                let _ = device.run(rx, &counters);
            }
        });
        let (child, renderer) = tokio::join!(
            Self::spawn(true),
            time::timeout(Duration::from_secs(2), opened)
        );
        if let (Ok(player), Ok(Ok(()))) = (child, renderer) {
            return Ok(Self {
                player,
                output: Output::Windows(tx, stats),
            });
        }
        drop(tx);
        Self::legacy().await
    }
}

impl Output {
    async fn consume(&self, out: Option<ChildStdout>) -> Result<()> {
        let (tx, stats) = match self {
            Self::Count => return count_pcm(out).await,
            Self::Ffplay => return std::future::pending().await,
            Self::Windows(tx, stats) => (tx, stats),
        };
        let diagnostics = env::args_os().any(|a| a == "--diagnostics");
        let mut sample = Instant::now();
        let mut out = out.context("Нет PCM-канала")?;
        let mut block = [0; size_of::<Block>()];
        loop {
            out.read_exact(&mut block).await?;
            // A burst of stale audio must not delay interaction. Never wait for
            // the render thread or grow an unbounded queue.
            match tx.try_send(block) {
                Ok(()) => (),
                Err(mpsc::TrySendError::Disconnected(_)) => bail!("Устройство вывода недоступно"),
                Err(mpsc::TrySendError::Full(_)) => {
                    stats.full.fetch_add(1, Relaxed);
                }
            }
            if diagnostics && sample.elapsed() >= Duration::from_secs(3) {
                sample = Instant::now();
                let report = format!(
                    "played={} empty={} overflow={}",
                    stats.written.load(Relaxed),
                    stats.gaps.load(Relaxed),
                    stats.full.load(Relaxed)
                );
                tokio::task::spawn_blocking(move || {
                    let _ = std::fs::write(crate::device::state().join("playout.log"), report);
                });
            }
        }
    }
}

use windows::Win32::{
    Media::Audio::{
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, IAudioClient,
        IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX,
        eMultimedia, eRender,
    },
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    },
};

struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: constructed once per successful CoInitializeEx on the render thread.
        unsafe { CoUninitialize() };
    }
}

struct Render {
    sink: IAudioRenderClient,
    client: IAudioClient,
    capacity: u32,
    started: bool,
    _com: Com, // dropped after both interfaces
}

fn has_room(capacity: u32, queued: u32) -> bool {
    // Keep at most four 10 ms packets in WASAPI. Excess stays in the bounded queue.
    capacity.min(SAMPLES * 4).saturating_sub(queued) >= SAMPLES
}

impl Render {
    fn open() -> Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: 48000,
            nAvgBytesPerSec: 192000,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: all interfaces remain on this thread. Only open the default
        // multimedia render endpoint in shared mode. No capture client exists.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let com = Com;
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let endpoint = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let client: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                500_000,
                0,
                &format,
                None,
            )?;
            let capacity = client.GetBufferSize()?;
            ensure!(capacity >= SAMPLES);
            let sink = client.GetService()?;
            Ok(Self {
                sink,
                client,
                capacity,
                started: false,
                _com: com,
            })
        }
    }

    fn run(&mut self, rx: mpsc::Receiver<Block>, stats: &Playout) -> Result<()> {
        while let Ok(block) = rx.recv() {
            // Prefetch a short burst on start and after silence. Never hold a
            // standalone sound indefinitely. The render thread owns this wait.
            if !self.started || unsafe { self.client.GetCurrentPadding()? } == 0 {
                if self.started {
                    stats.gaps.fetch_add(1, Relaxed);
                }
                let deadline = std::time::Instant::now() + Duration::from_millis(32);
                let mut extra = Vec::with_capacity(3);
                for _ in 0..3 {
                    match rx
                        .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    {
                        Ok(next) => extra.push(next),
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                    }
                }
                self.write(&block)?;
                for next in &extra {
                    self.write(next)?;
                }
                stats.written.fetch_add(extra.len() as u64 + 1, Relaxed);
            } else {
                self.write(&block)?;
                stats.written.fetch_add(1, Relaxed);
            }
        }
        Ok(())
    }

    fn write(&mut self, data: &Block) -> Result<()> {
        // SAFETY: the single writer requests exactly 480 stereo samples. The
        // 1,920-byte slice is copied before release. No borrowed pointers escape.
        unsafe {
            let start = Instant::now();
            while !has_room(self.capacity, self.client.GetCurrentPadding()?) {
                ensure!(
                    start.elapsed() < Duration::from_millis(250),
                    "Вывод WASAPI остановлен"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
            let dst = self.sink.GetBuffer(SAMPLES)?;
            if dst.is_null() {
                let _ = self.sink.ReleaseBuffer(0, 0);
                bail!("Недоступен буфер WASAPI");
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            self.sink.ReleaseBuffer(SAMPLES, 0)?;
            if !self.started {
                self.client.Start()?;
                self.started = true;
            }
        }
        Ok(())
    }
}

impl Drop for Render {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: the render client and apartment are still alive.
            let _ = unsafe { self.client.Stop() };
        }
    }
}

// One raw ELD access unit per RTP packet. Extend the 16-bit sequence for RTCP,
// ignoring retransmits and old packets instead of playing them out of order.
fn next_seq(previous: Option<u32>, seq: u16) -> Option<u32> {
    let Some(prev) = previous else {
        return Some(seq.into());
    };
    let step = seq.wrapping_sub(prev as u16);
    (1..=32767)
        .contains(&step)
        .then(|| prev.wrapping_add(step.into()))
}

async fn receive(
    socket: &mut UdpSocketHandle,
    port: u16,
    local: u32,
    remote: u32,
    mut input: ChildStdin,
) -> Result<()> {
    let mut report = ReportBlock {
        source_ssrc: remote,
        ..Default::default()
    };
    let mut sr: Option<Instant> = None;
    let mut previous = None;
    let mut timestamp_ms: u32 = 0;
    let mut tick = time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            // iOS sends no RTP during silence but expects reports even before the first sound.
            _ = tick.tick() => {
                if let Some(t) = sr { report.dlsr = (t.elapsed().as_secs_f32()*65536.) as u32; }
                socket.send_to(port, build_liveness(local,"Privet",&[report])).await?;
            }
            packet = socket.recv() => {
                let packet = packet?;
                if is_rtcp(&packet.data) {
                    if let Some(sender) = SenderReport::parse_first(&packet.data) {
                        report.lsr = sender.ntp_middle;
                        sr = Some(Instant::now());
                    }
                    continue;
                }
                let Some(r) = RtpPacket::parse(&packet.data) else { continue };
                if r.payload_type != 101 || r.ssrc != remote {continue;}
                let Some(seq) = next_seq(previous, r.sequence_number) else {continue};
                previous = Some(seq);
                report.highest_seq = seq;
                let Some(block) = cluster(timestamp_ms, r.payload) else {continue};
                time::timeout(Duration::from_secs(2), input.write_all(&block)).await??;
                timestamp_ms = timestamp_ms.wrapping_add(10);
            }
        }
    }
}

// Matroska preserves both raw access-unit boundaries and 48 kHz. ADTS can't
// signal AAC-ELD. The ASC f8 e6 50 00 sets frameLengthFlag (480, not 512).
const HEADER: &[u8] = b"\x1a\x45\xdf\xa3\x93\x42\x82\x88matroska\x42\x87\x81\x04\x42\x85\x81\x02\
    \x18\x53\x80\x67\xff\x15\x49\xa9\x66\x99\x2a\xd7\xb1\x83\x0f\x42\x40\
    \x4d\x80\x86Privet\x57\x41\x86Privet\x16\x54\xae\x6b\xa5\xae\xa3\xd7\x81\x01\
    \x73\xc5\x81\x01\x83\x81\x02\x86\x85A_AAC\x63\xa2\x84\xf8\xe6\x50\x00\
    \xe1\x89\xb5\x84\x47\x3b\x80\x00\x9f\x81\x02";

fn cluster(timestamp_ms: u32, au: &[u8]) -> Option<Vec<u8>> {
    // Use fixed 2-byte EBML sizes. A 10 ms compressed AU is typically < 1 KiB.
    if au.is_empty() || au.len() > 8192 {
        return None;
    }
    let size = 0x4000 | au.len() as u16;
    let mut out = Vec::with_capacity(19 + au.len());
    out.extend_from_slice(b"\x1f\x43\xb6\x75");
    out.extend_from_slice(&(size + 13).to_be_bytes());
    out.extend_from_slice(b"\xe7\x84");
    out.extend_from_slice(&timestamp_ms.to_be_bytes());
    out.push(0xa3);
    out.extend_from_slice(&(size + 4).to_be_bytes());
    out.extend_from_slice(b"\x81\x00\x00\x80");
    out.extend_from_slice(au);
    Some(out)
}

fn decoder(pcm: bool) -> Command {
    let mut exe = env::var_os("PRIVET_FFMPEG")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let installed =
                PathBuf::from(r"C:\ProgramData\chocolatey\lib\ffmpeg\tools\ffmpeg\bin\ffmpeg.exe");
            if installed.exists() {
                installed
            } else {
                PathBuf::from("ffmpeg.exe")
            }
        });
    if !pcm {
        exe = env::var_os("PRIVET_FFPLAY")
            .map(PathBuf::from)
            .unwrap_or_else(|| exe.with_file_name("ffplay.exe"));
    }
    let mut cmd = Command::new(exe);
    cmd.creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostats",
        "-probesize",
        "32",
        "-analyzeduration",
        "1",
        "-flags",
        "low_delay",
        "-protocol_whitelist",
        "pipe",
        "-f",
        "matroska",
    ]);
    if pcm {
        cmd.args([
            "-i",
            "pipe:0",
            "-flush_packets",
            "1",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdout(Stdio::piped());
    } else {
        cmd.args(["-nodisp", "-autoexit", "-sync", "audio", "-i", "pipe:0"])
            .stdout(Stdio::null());
    }
    cmd
}

// Manual null-output check. Only a numeric counter goes to disk, never PCM.
async fn count_pcm(output: Option<ChildStdout>) -> Result<()> {
    let Some(mut out) = output else {
        return std::future::pending().await;
    };
    let path = crate::device::state().join("audio-check.txt");
    std::fs::write(&path, "0")?;
    let mut pcm = [0; 480 * 2 * 2];
    let mut count = 0u64;
    let mut last = Instant::now();
    loop {
        out.read_exact(&mut pcm).await?;
        count += 1;
        if count == 1 || last.elapsed() >= Duration::from_secs(1) {
            std::fs::write(&path, count.to_string())?;
            last = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "opens a real shared Windows render endpoint with digital silence"]
    fn wasapi_silent_smoke() {
        let mut output = Render::open().unwrap();
        let silence = [0; size_of::<Block>()];
        output.write(&silence).unwrap();
        output.write(&silence).unwrap();
        assert!(output.started);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(unsafe { output.client.GetCurrentPadding() }.unwrap(), 0);
    }

    #[test]
    fn limits_render_padding_even_with_large_device_buffers() {
        assert_eq!(size_of::<Block>(), 1920);
        assert!(has_room(480, 0));
        assert!(!has_room(479, 0));
        assert!(!has_room(480, 1));
        assert!(!has_room(480, 500));
        assert!(has_room(4800, 960));
        assert!(has_room(4800, 1440));
        assert!(!has_room(4800, 1441));
    }

    #[tokio::test]
    #[ignore = "synthetic input and in-memory sink; requires ffmpeg.exe"]
    async fn decoded_burst_is_bounded_even_while_sink_is_stalled() -> Result<()> {
        let mut proc = Backend::spawn(true).await?;
        let mut input = proc.stdin.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(BACKLOG);
        let stats = Arc::new(Playout::default());
        let output = Output::Windows(tx, stats.clone());
        let mut task = std::pin::pin!(output.consume(proc.stdout.take()));
        input.write_all(HEADER).await?;
        for i in 0..15 {
            input
                .write_all(&cluster(i * 10, &[0; 128]).unwrap())
                .await?;
        }
        drop(input);
        // Drain PCM without reading the sink. EOF is expected. The player
        // must never wait for blocked render or accumulate 150 ms of PCM.
        let result = time::timeout(Duration::from_secs(3), &mut task).await?;
        let error = result.unwrap_err().downcast::<std::io::Error>()?;
        assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
        assert!(proc.wait().await?.success());
        assert_eq!(rx.try_iter().count(), BACKLOG);
        assert_eq!(stats.full.load(Relaxed), 15 - BACKLOG as u64);
        Ok(())
    }

    #[test]
    fn only_a_single_system_output_source_is_accepted() {
        let mut connection = plist::Dictionary::new();
        assert!(!system_output(&connection));
        let mut source = plist::Dictionary::new();
        source.insert("audioSystemOutput".into(), plist::Dictionary::new().into());
        connection.insert("source".into(), source.clone().into());
        assert!(system_output(&connection));
        source.insert("microphone".into(), plist::Dictionary::new().into());
        connection.insert("source".into(), source.clone().into());
        assert!(!system_output(&connection));
        source.remove("audioSystemOutput");
        connection.insert("source".into(), source.into());
        assert!(!system_output(&connection));
    }

    #[test]
    fn sequence_wrap_and_duplicate_handling() {
        assert_eq!(next_seq(None, 65535), Some(65535));
        assert_eq!(next_seq(Some(65535), 0), Some(65536));
        assert_eq!(next_seq(Some(65536), 0), None);
        assert_eq!(next_seq(Some(65536), 65535), None);
        assert_eq!(next_seq(Some(65536), 2), Some(65538));
    }

    #[test]
    fn ebml_sizes_are_bounded_and_big_endian() {
        assert!(cluster(0, &[]).is_none());
        assert!(cluster(0, &[0; 8193]).is_none());
        let block = cluster(0x1234, &[4; 201]).unwrap();
        assert_eq!(block.len(), 220);
        assert_eq!(&block[4..6], &[0x40, 214]);
        assert_eq!(&block[8..12], &[0, 0, 0x12, 0x34]);
        assert_eq!(&block[13..15], &[0x40, 205]);
        assert_eq!(&block[19..], &[4; 201]);
    }

    #[tokio::test]
    #[ignore = "requires FFmpeg and ffplay, synthetic silence only, no device"]
    async fn synthetic_eld_playback_and_pcm() -> Result<()> {
        for check in [true, false] {
            let mut cmd = decoder(check);
            // Do not open speakers or any physical audio device.
            cmd.env("SDL_AUDIODRIVER", "dummy");
            let mut proc = cmd.spawn()?;
            let mut input = proc.stdin.take().unwrap();
            let send = async move {
                input.write_all(HEADER).await?;
                for i in 0..10 {
                    input
                        .write_all(&cluster(i * 10, &[0; 128]).unwrap())
                        .await?;
                }
                drop(input);
                Ok::<_, std::io::Error>(())
            };
            let (sent, result) = time::timeout(Duration::from_secs(8), async {
                tokio::join!(send, proc.wait_with_output())
            })
            .await?;
            sent?;
            let output = result?;
            ensure!(output.status.success());
            if check {
                assert_eq!(output.stdout.len(), 10 * 480 * 2 * 2);
                assert!(output.stdout.iter().all(|n| *n == 0));
            }
        }
        Ok(())
    }
}

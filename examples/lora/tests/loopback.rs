//! Transmitter -> channel -> receiver loopback tests.
use futuresdr::blocks::VectorSink;
use futuresdr::blocks::VectorSource;
use futuresdr::prelude::*;
use futuresdr::runtime::dev::prelude::*;

use lora::build_lora_rx_soft_decoding;
use lora::build_lora_tx;
use lora::utils::Bandwidth;
use lora::utils::Channel;
use lora::utils::CodeRate;
use lora::utils::HeaderMode;
use lora::utils::LdroMode;
use lora::utils::SpreadingFactor;
use lora::utils::SynchWord;

const OS: usize = 4;
const CENTER_FREQ: f64 = 868.1e6;

fn sf_value(sf: SpreadingFactor) -> usize {
    sf.into()
}

fn samples_per_symbol(sf: SpreadingFactor) -> usize {
    (1 << sf_value(sf)) * OS
}

/// Modulates `payloads` with `gap` samples of padding between frames.
fn transmit(sf: SpreadingFactor, payloads: &[Vec<u8>], gap: usize) -> Result<Vec<Complex32>> {
    let mut fg = Flowgraph::new();
    let tx = build_lora_tx(
        &mut fg,
        Bandwidth::BW125,
        sf,
        CodeRate::CR_4_5,
        true,
        LdroMode::AUTO,
        HeaderMode::Explicit,
        OS,
        SynchWord::Private,
        Some(8),
        gap / 2,
    )?;
    let snk = VectorSink::<Complex32>::new(1 << 20);
    connect!(fg, tx > snk);
    let tx: BlockId = tx.into();
    let (task, handle) = Runtime::new().start(fg)?.split();
    block_on(async {
        for p in payloads {
            handle.post(tx, "msg", Pmt::Blob(p.clone())).await?;
        }
        handle.post(tx, "msg", Pmt::Finished).await
    })?;
    let fg = block_on(task)?;
    Ok(fg.block(&snk)?.items().clone())
}

/// Delays `x` by `delay` samples and simulates a transmitter whose crystal is
/// off by `ppm`: the carrier is shifted by `ppm` at 868.1 MHz and the sample
/// clock runs `ppm` fast (linear interpolation).
fn channel(x: &[Complex32], delay: usize, ppm: f64) -> Vec<Complex32> {
    let scale = 1.0 + ppm * 1e-6;
    let cfo = ppm * 1e-6 * CENTER_FREQ / (125e3 * OS as f64);
    let len = (x.len() as f64 / scale) as usize - 1;
    let mut y = vec![Complex32::new(0.0, 0.0); delay];
    y.extend((0..len).map(|n| {
        let t = n as f64 * scale;
        let i = t as usize;
        let frac = (t - i as f64) as f32;
        let s = x[i] * (1.0 - frac) + x[i + 1] * frac;
        s * Complex32::from_polar(1.0, (std::f64::consts::TAU * cfo * n as f64) as f32)
    }));
    // flush the receiver
    y.extend(vec![Complex32::new(0.0, 0.0); 1 << 16]);
    y
}

/// Runs the receiver and returns the payloads of frames that passed the CRC.
fn receive(sf: SpreadingFactor, samples: Vec<Complex32>) -> Result<Vec<Vec<u8>>> {
    let mut fg = Flowgraph::new();
    let (frame_sync, decoder) = build_lora_rx_soft_decoding(
        &mut fg,
        Channel::EU868_1,
        Bandwidth::BW125,
        sf,
        HeaderMode::Explicit,
        LdroMode::AUTO,
        Some(&[SynchWord::Private]),
        OS,
        None,
        None,
        false,
        None,
    )?;
    let src = VectorSource::<Complex32>::new(samples);
    let snk = PayloadSink::default();
    connect!(fg, src > frame_sync; decoder.out | snk);
    let fg = Runtime::new().run(fg)?;
    Ok(fg.block(&snk)?.payloads.clone())
}

#[derive(Block, Default)]
#[message_inputs(r#in)]
struct PayloadSink {
    payloads: Vec<Vec<u8>>,
}

impl PayloadSink {
    async fn r#in(
        &mut self,
        io: &mut WorkIo,
        _mo: &mut MessageOutputs,
        _meta: &BlockMeta,
        p: Pmt,
    ) -> Result<Pmt> {
        match p {
            // the decoder output includes the two CRC bytes
            Pmt::Blob(b) => self.payloads.push(b[..b.len() - 2].to_vec()),
            Pmt::Finished => io.finished = true,
            _ => {}
        }
        Ok(Pmt::Ok)
    }
}

impl Kernel for PayloadSink {}

fn payloads(n: usize, len: usize) -> Vec<Vec<u8>> {
    (0..n)
        .map(|i| {
            let mut p = format!("frame {i:02} ").into_bytes();
            p.resize(len, b'.');
            p
        })
        .collect()
}

/// Sends `sent` through the channel at each delay and checks that all frames are received.
fn assert_loopback(
    sf: SpreadingFactor,
    sent: &[Vec<u8>],
    gap: usize,
    delays: impl IntoIterator<Item = usize>,
    ppm: f64,
) -> Result<()> {
    let x = transmit(sf, sent, gap)?;
    for delay in delays {
        let received = receive(sf, channel(&x, delay, ppm))?;
        let lossy = |p: &[Vec<u8>]| -> Vec<String> {
            p.iter()
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect()
        };
        assert_eq!(
            lossy(&received),
            lossy(sent),
            "{sf:?}, delay {delay}, {ppm} ppm"
        );
    }
    Ok(())
}

#[test]
fn sf7() -> Result<()> {
    let sf = SpreadingFactor::SF7;
    assert_loopback(sf, &payloads(4, 20), 8 * samples_per_symbol(sf), [0], 0.0)
}

#[test]
fn sf7_sample_delays() -> Result<()> {
    let sf = SpreadingFactor::SF7;
    let sps = samples_per_symbol(sf);
    assert_loopback(sf, &payloads(10, 20), 8 * sps, 0..2 * OS, 0.0)
}

#[test]
fn sf7_back_to_back() -> Result<()> {
    let sf = SpreadingFactor::SF7;
    let sps = samples_per_symbol(sf);
    assert_loopback(sf, &payloads(10, 29), 2 * sps, [0], 0.0)
}

#[test]
fn sf7_short_payloads() -> Result<()> {
    let sf = SpreadingFactor::SF7;
    let sps = samples_per_symbol(sf);
    let sent = vec![vec![0x42], vec![0x12, 0x34], vec![0x56]];
    assert_loopback(sf, &sent, 8 * sps, [0], 0.0)
}

#[test]
fn sf12_crystal_offset() -> Result<()> {
    let sf = SpreadingFactor::SF12;
    let sps = samples_per_symbol(sf);
    for ppm in [-25.0, -20.0, -15.0, 15.0, 20.0, 25.0] {
        assert_loopback(sf, &payloads(2, 20), 8 * sps, 0..OS, ppm)?;
    }
    Ok(())
}

#[test]
fn sf12_preamble_drift() -> Result<()> {
    // At this offset the last preamble upchirp drifts to bin N - 2.
    let sf = SpreadingFactor::SF12;
    let sps = samples_per_symbol(sf);
    assert_loopback(sf, &payloads(3, 20), 8 * sps, 0..OS, -35.0)
}

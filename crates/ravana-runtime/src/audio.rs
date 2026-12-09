//! The audio workers' figures for F3. Once a second this reads the busy
//! time of the audio worker threads and the DSP blocks that completed late,
//! and sends them to the panel. Late blocks are also logged.

/// Adds the once-a-second report of the audio workers.
pub(crate) fn install() {
    ravana_graphics::output::meter::add_speaker(speak);
}

/// Sends the audio workers' busy milliseconds and late blocks of the last
/// second to F3, and logs any late blocks.
fn speak(_frames: u64, _long: bool) {
    let (busy, jobs, late) = ravana_audio::take_audio_work();
    if jobs == 0 && late == 0 {
        return;
    }
    let milliseconds = milliseconds(busy);
    ravana_graphics::output::overlay::audio_second(milliseconds, late);
    if late > 0 {
        tracing::info!(target: "audio", late, jobs, busy_ms = %format!("{milliseconds:.1}"), "audio DSP blocks completed late in the last second");
    }
}

/// `nanos` in milliseconds.
#[expect(clippy::cast_precision_loss, reason = "a second's nanoseconds fit")]
fn milliseconds(nanos: u64) -> f64 {
    nanos as f64 / 1e6
}

#[cfg(test)]
mod tests {
    use super::milliseconds;

    /// Nanoseconds read as milliseconds.
    #[test]
    fn reads_milliseconds() {
        assert!((milliseconds(2_500_000) - 2.5).abs() < f64::EPSILON);
    }
}

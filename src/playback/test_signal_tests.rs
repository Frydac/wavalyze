use super::*;

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

fn db(gain: f32) -> f32 {
    20.0 * gain.log10()
}

#[test]
fn pink_noise_rms_matches_the_constant() {
    let mut noise = PinkNoise::default();
    let samples: Vec<f32> = (0..480_000).map(|_| noise.next_sample()).collect();
    let measured = rms(&samples);
    assert!(
        (db(measured) - db(PINK_RMS)).abs() < 0.5,
        "measured RMS {measured}"
    );
}

#[test]
fn plays_at_minus_20_dbfs_on_one_output_only() {
    let controls = Controls::new(2, 1.0);
    let mut render = Render::new(4, controls.clone());
    let mut out = vec![1.0; 4 * 96_000];
    render.process(&mut out);
    // Skip the fade-in.
    let output: Vec<f32> = out.chunks(4).skip(48_000).map(|f| f[2]).collect();
    assert!((db(rms(&output)) - LEVEL_DB).abs() < 1.0);
    assert!(
        out.chunks(4)
            .all(|f| f[0] == 0.0 && f[1] == 0.0 && f[3] == 0.0)
    );
}

#[test]
fn follows_the_output_and_the_master_gain() {
    let controls = Controls::new(0, 1.0);
    let mut render = Render::new(2, controls.clone());
    let mut out = vec![0.0; 2 * 48_000];
    render.process(&mut out);
    controls.set_output(1);
    controls.set_master_gain(0.1);
    render.process(&mut out);
    assert!(out.chunks(2).all(|f| f[0] == 0.0));
    let output: Vec<f32> = out.chunks(2).skip(24_000).map(|f| f[1]).collect();
    assert!((db(rms(&output)) - (LEVEL_DB - 20.0)).abs() < 1.0);
}

#[test]
fn starts_silent_and_fades_in() {
    let controls = Controls::new(0, 1.0);
    let mut render = Render::new(1, controls);
    let mut out = vec![0.0; 2000];
    render.process(&mut out);
    assert!(out[0].abs() < 0.001);
    assert!(rms(&out[..100]) < rms(&out[1000..]));
}

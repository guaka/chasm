fn main() -> anyhow::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .unwrap_or_else(|| "chasm-demo.wav".into());
    chasm_audio::export(&engine::Song::default(), std::path::Path::new(&path))
}

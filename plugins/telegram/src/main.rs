fn main() {
    vendetta_chat_router::plugin::main(
        vendetta_telegram::PLUGIN,
        "Telegram",
        env!("CARGO_PKG_VERSION"),
        vendetta_telegram::validate,
        vendetta_telegram::start,
    );
}

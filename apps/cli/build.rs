/// Embeds the slate runner icon in `apollo-runner.exe`, beside the orange Desktop `apollo.exe`.
fn main() {
    println!("cargo:rerun-if-changed=icons/apollo-runner.rc");
    println!("cargo:rerun-if-changed=icons/apollo-runner.ico");
    embed_resource::compile("icons/apollo-runner.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("embed the apollo-runner icon");
}

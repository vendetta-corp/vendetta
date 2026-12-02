//! `vendetta-provision-podman`: sandboxes as rootless Podman containers,
//! through the CLI subset Docker shares (`vendetta-provision-docker`'s library).

fn main() {
    vendetta_provision::run(&vendetta_provision_docker::Oci::new(
        vendetta_provision_docker::Kind::Podman,
    ))
}

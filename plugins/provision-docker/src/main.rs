//! `vendetta-provision-docker`: sandboxes as rootful Docker containers.

fn main() {
    vendetta_provision::run(&vendetta_provision_docker::Oci::new(
        vendetta_provision_docker::Kind::Docker,
    ))
}

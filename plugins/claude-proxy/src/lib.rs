//! What the Claude proxy's binary is made of, and other plugins share: the
//! HTTP relay (`forward`), the git proxy over a SOCKS socket (`git`), and the
//! admin's Claude login (`token`).
pub mod forward;
pub mod git;
pub mod listen;
pub mod share;
pub mod token;

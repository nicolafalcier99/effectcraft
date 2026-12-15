//! The integration tests of craft-link, one binary: the wire format as another program writes and
//! reads it (`wire`), the server loop (`serve`) and the client against a helper process
//! (`process`).

mod process;
mod serve;
mod wire;

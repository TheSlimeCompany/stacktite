#![deny(clippy::print_stdout)]

mod output;
mod server;
mod unavailable;

pub use unavailable::Unavailable;

use rmcp::service::{QuitReason, ServerInitializeError, serve_server};
use stacktite_ledger::Ledger;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::output::Output;
use crate::server::Server;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not start the MCP server")]
    Runtime(#[source] std::io::Error),
    #[error("the client did not start an MCP session")]
    NotInitialized(#[source] Box<ServerInitializeError>),
    #[error("the MCP server stopped unexpectedly")]
    Stopped(#[source] tokio::task::JoinError),
}

pub fn run(ledger: Result<Ledger, Unavailable>) -> Result<(), Error> {
    run_over(Server::new(ledger), tokio::io::stdin(), tokio::io::stdout())
}

fn run_over(
    server: Server,
    input: impl AsyncRead + Send + Unpin + 'static,
    output: impl AsyncWrite + Send + Unpin + 'static,
) -> Result<(), Error> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(Error::Runtime)?;
    let served = runtime.block_on(serve(server, input, output));
    runtime.shutdown_background();
    served
}

async fn serve(
    server: Server,
    input: impl AsyncRead + Send + Unpin + 'static,
    output: impl AsyncWrite + Send + Unpin + 'static,
) -> Result<(), Error> {
    let (output, client_gone) = Output::new(output);
    let service = match serve_server(server, (input, output)).await {
        Ok(service) => service,
        Err(
            ServerInitializeError::ConnectionClosed(_)
            | ServerInitializeError::TransportError { .. },
        ) => return Ok(()),
        Err(err) => return Err(Error::NotInitialized(Box::new(err))),
    };
    let quit = tokio::select! {
        quit = service.waiting() => quit,
        () = client_gone.notified() => return Ok(()),
    };
    match quit {
        Ok(QuitReason::JoinError(err)) | Err(err) => Err(Error::Stopped(err)),
        Ok(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests;

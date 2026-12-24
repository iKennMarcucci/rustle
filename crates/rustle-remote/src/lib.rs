#![forbid(unsafe_code)]

mod askpass;
mod broker;
mod command;
mod config;
mod endpoint;
mod helper;
mod ids;
mod messages;
mod model;
mod store;
mod wire;

pub use askpass::{
    Action, AskNote, Connection, Effect, Expected, Phase, Prompt, PromptKind, QUIET_MS, Wanted,
    classify, expected_for,
};
pub use broker::{
    ASKPASS_VARIABLE, Broker, BrokerConfig, BrokerEvent, Clock, ConnectionId, Dialog, DialogAnswer,
    EventSink, Members, REQUIRE_VARIABLE, Refusal, Registration, ReleaseFailure,
};
pub use command::{
    AGENT_VARIABLE, CommandOptions, Effective, SshCommand, Word, agent_pipe, config_command,
    double_percent, effective_command, parse_effective, proxy_words, quote, reaches_ssh, render,
    ssh_command,
};
pub use config::{
    ConfigFs, ConfigHost, ConfigHosts, ConfigRead, MAX_DEPTH, MAX_FILE_BYTES, MAX_FILES, MAX_HOSTS,
    ReadProblem, ReadProblemKind, read_config,
};
pub use endpoint::{AskpassListener, AskpassStream, Peer};
pub use helper::{ask, run_helper};
pub use ids::HostUid;
pub use model::{
    Auth, Field, Host, MAX_ADDRESS_BYTES, MAX_HOPS, MAX_IDENTITY_BYTES, MAX_NAME_CHARS,
    MAX_USER_BYTES, Problem, SecretKind, address_problem, chain, expand_home, identity_problem,
    jump_choices, list_order, name_problem, parse_port, user_problem,
};
pub use store::{HostStore, HostStoreError};
pub use wire::{
    MAX_PROMPT_BYTES, MAX_REPLY_BYTES, MAX_REQUEST_BYTES, PROMPT_KIND_VARIABLE, Reply, Request,
    SOCKET_VARIABLE, TOKEN_BYTES, TOKEN_VARIABLE, Token, WireError, decode_reply, decode_request,
    encode_reply, encode_request, frame_length,
};

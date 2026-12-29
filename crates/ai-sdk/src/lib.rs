//! `stakit-ai-sdk` — provider-agnostic primitives for building LLM agents.
//!
//! This crate is a toolbox, not a fixed agent: a `Provider` abstraction over
//! LLM backends (Claude, `OpenAI`, or your own), a typed tool system, an
//! injectable agent loop, MCP and skill loading, and token-usage + cost
//! telemetry. It depends on nothing from `stakit-router`; integration with a
//! router (or any host) happens through the agent's generic context type.
//!
//! Build order: this crate currently provides the core data model (messages,
//! usage/cost, cache strategy, errors); providers, tools and the agent loop
//! layer on top.

mod agent;
mod agent_cx;
mod cache;
mod cancel;
mod control;
mod cx;
mod error;
mod llm;
mod loop_event;
mod mcp;
mod message;
mod middleware;
mod provider;
mod retry;
mod skill;
mod tool;
mod usage;

pub use agent::{Agent, AgentRun};
pub use agent_cx::AgentCx;
pub use cache::{
    CacheCapabilities, CacheStrategy, CacheTarget, CacheTtl, ExplicitCacheCapabilities,
};
pub use cancel::CancelToken;
pub use control::{Approval, Flow};
pub use cx::ToolCx;
pub use error::{AgentError, ProviderError, ToolError};
pub use llm::{Extraction, ExtractionError, LLM};
pub use loop_event::{
    AgentEvent, Finish, Outcome, PendingToolCall, Step, StopCond, ToolCallRecord, ToolOutcome,
};
pub use mcp::http::{
    MAX_RESPONSE_BYTES as MCP_MAX_RESPONSE_BYTES, McpHttp, McpHttpClient, McpHttpRequest,
    McpHttpResponse,
};
pub use mcp::{McpConfig, McpServer, McpTool, McpToolSet, McpTransport};
pub use message::{
    AssistantContent, Document, Image, Message, SystemPrompt, Thinking, ToolResultPart, UserContent,
};
pub use middleware::AgentMiddleware;
pub use provider::{
    ChatRequest, ChatResponse, DEFAULT_RESPONSE_BYTE_LIMIT, EventStream, MAX_RESPONSES_FRAME_BYTES,
    MAX_STREAM_BLOCK_BYTES, MAX_STREAM_FRAME_BYTES, MAX_STREAM_OPEN_BLOCKS,
    MAX_STREAM_RESPONSE_BLOCKS, MAX_STREAM_RESPONSE_BYTES, Provider, ProviderCapabilities,
    StopReason, StreamEvent, ThinkingConfig, ThinkingSupport, ToolChoice, ToolDef, event_stream,
};
pub use retry::{RetryPolicy, Retryable, classify};
pub use skill::{Skill, SkillContent, SkillLoader};
pub use tool::{NoToolArgs, Tool, ToolDyn, ToolRegistry, ToolSet, TypedTool};
pub use usage::{ModelPrice, Pricing, Usage};

/// A boxed, `Send` future — the return type of [`Tool::run`].
pub use futures::future::BoxFuture;

/// The `#[tool]` attribute macro.
pub use stakit_ai_sdk_derive::tool;

#[cfg(feature = "claude")]
pub use provider::claude::thinks_unasked as claude_thinks_unasked;
/// The built-in Anthropic Claude provider.
#[cfg(feature = "claude")]
pub use provider::claude::{ClaudeClient, ClaudeModel};

/// The built-in `OpenAI` provider (Chat Completions and Responses).
#[cfg(feature = "openai")]
pub use provider::openai::{OpenAiClient, OpenAiModel, OpenAiResponsesModel};

/// Internal test hooks for offline provider-body/cache assertions. Not part of
/// the stable public API; shapes may change without notice.
#[doc(hidden)]
pub mod test_support {
    /// Bounded offline assertions for third-party provider implementations.
    pub mod contract;
    /// Builds the Anthropic request body for a [`crate::ChatRequest`].
    #[cfg(feature = "claude")]
    pub use crate::provider::claude::build_request_body as claude_body;
    /// Builds the `OpenAI` request body for a [`crate::ChatRequest`].
    #[cfg(feature = "openai")]
    pub use crate::provider::openai::build_request_body as openai_body;
}

use async_openai::error::OpenAIError;
use async_openai::types::chat::{
   ChatCompletionRequestMessage, ChatCompletionRequestSystemMessageArgs, ChatCompletionRequestUserMessageArgs,
   CompletionUsage, CreateChatCompletionRequestArgs, CreateChatCompletionResponse, ResponseFormat, Verbosity,
};
use async_openai::{config::OpenAIConfig, Client};
use log::debug;
use serde::Deserialize;
use serde_json::Value;

use crate::{get_api_key, warn_if_free_model, OPENROUTER_BASE_URL};

#[derive(Debug, Deserialize)]
pub struct InferenceResponse {
   pub message: String,
   pub usage: Option<CompletionUsage>,
}

impl From<CreateChatCompletionResponse> for InferenceResponse {
   fn from(value: CreateChatCompletionResponse) -> Self {
      let message = value
         .choices
         .first()
         .map(|c| c.message.content.clone())
         .unwrap_or_default()
         .unwrap_or_default();
      Self {
         message,
         usage: value.usage,
      }
   }
}

pub async fn invoke_model(
   prompt: &str,
   model: &str,
   preamble: &str,
   max_tokens: u32,
   verbosity: Verbosity,
   response_format: ResponseFormat,
) -> Result<String, String> {
   debug!(
      "invoke {model}, with {} estimated input tokens, and max output tokens preference of {max_tokens}",
      prompt.estimate_token_count() + preamble.estimate_token_count()
   );
   warn_if_free_model(model, Some(true));

   let config = OpenAIConfig::new()
      .with_api_base(OPENROUTER_BASE_URL)
      .with_api_key(get_api_key());
   let client = Client::with_config(config);

   let messages: Vec<ChatCompletionRequestMessage> = vec![
      ChatCompletionRequestSystemMessageArgs::default()
         .content(preamble)
         .build()
         .map_err(|e| format!("failed to build inference system message: {e}"))?
         .into(),
      ChatCompletionRequestUserMessageArgs::default()
         .content(prompt)
         .build()
         .map_err(|e| format!("failed to build inference lint prompt: {e}"))?
         .into(),
   ];

   let req = CreateChatCompletionRequestArgs::default()
      .model(model)
      .messages(messages)
      .max_completion_tokens(max_tokens)
      .n(1)
      .verbosity(verbosity)
      .response_format(response_format)
      .build()
      .map_err(|e| format!("failed to build inference request: {e}"))?;

   debug!("sending inference request to {model}");

   let res: InferenceResponse = match client.chat().create(req).await {
      Ok(res) => Ok(res.into()),
      Err(OpenAIError::JSONDeserialize(e, raw)) => {
         let raw_json = serde_json::from_str::<Value>(&raw).unwrap_or_default();
         // try to pull a human-readable error message out of the raw json body
         if let Some(err_msg) = raw_json["error"]["message"]
            .as_str()
            .map(|hint| format!("OpenRouter returned an error: {hint}"))
         {
            Err(err_msg)
         } else {
            // try to deserialize InferenceResponse fields directly
            let usage = serde_json::from_value::<CompletionUsage>(raw_json["usage"].clone()).ok();
            let message = raw_json["choices"][0]["message"]["content"]
               .as_str()
               .ok_or(e.to_string())?
               .to_owned();
            let data = InferenceResponse { usage, message };
            Ok(data)
         }
      }
      Err(OpenAIError::ApiError(e)) => Err(format!("{model} rejected the request: {}", e.message)),
      Err(OpenAIError::FileSaveError(e)) => Err(format!("Failed to save a file needed for the request: {e}")),
      Err(OpenAIError::FileReadError(e)) => Err(format!("Failed to read a file needed for the request: {e}")),
      Err(OpenAIError::Reqwest(_)) => Err(format!(
         "Could not reach {model} - check your internet connection and try again"
      )),
      Err(OpenAIError::StreamError(_)) => Err(format!(
         "The connection to {model} was interrupted mid-response. Try again."
      )),
      Err(OpenAIError::InvalidArgument(e)) => Err(format!(
         "An invalid argument was passed to {model}. This is likely a bug - please report it. ({e})",
      )),
   }?;

   if let Some(usage) = &res.usage {
      debug!(
         "{model} processed {} input tokens, and produced {} output tokens",
         usage.prompt_tokens, usage.completion_tokens
      );
   }

   Ok(res.message)
}

trait TokenCount {
   fn estimate_token_count(&self) -> usize;
}

impl<T: AsRef<str>> TokenCount for T {
   fn estimate_token_count(&self) -> usize {
      (self.as_ref().len() / 3).max(1)
   }
}

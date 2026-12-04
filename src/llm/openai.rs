use super::*;
use crate::config::Llm;
use anyhow::{anyhow, ensure};
use futures::StreamExt;
use serde_json::{Value, json};
use std::collections::HashMap;
pub struct OpenAi {
    client: reqwest::Client,
    config: Llm,
    key: String,
}
impl OpenAi {
    pub fn new(config: Llm, key: String) -> Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(90))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            config,
            key,
        })
    }
}
#[async_trait]
impl Provider for OpenAi {
    async fn extract(&self, ctx: &Context) -> Result<Output> {
        let mut schema = serde_json::to_value(schemars::schema_for!(Extraction))?;
        strict_schema(&mut schema);
        let (model_context, references) = aliased_context(ctx);
        let mut payload = json!({
            "model":self.config.model,"temperature":0,"max_tokens":self.config.output_tokens,
            "messages":[{"role":"system","content":SYSTEM},{"role":"user","content":serde_json::to_string(&model_context)?}],
            "response_format":{"type":"json_schema","json_schema":{"name":"operational_items","strict":true,"schema":schema}}
        });
        if self.config.provider_require_parameters {
            payload["provider"] = json!({"require_parameters": true});
        }
        if let Some(effort) = &self.config.reasoning_effort {
            payload["reasoning"] = json!({"effort": effort});
        }
        let response = self
            .client
            .post(format!(
                "{}/chat/completions",
                self.config.endpoint.trim_end_matches('/')
            ))
            .bearer_auth(&self.key)
            .json(&payload)
            .send()
            .await
            .map_err(|_| anyhow!("provider transport failed"))?;
        ensure!(
            response.status().is_success(),
            "provider rejected request (status {})",
            response.status().as_u16()
        );
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| anyhow!("provider response failed"))?;
            ensure!(
                bytes.len() + chunk.len() <= 2_000_000,
                "provider response too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        let v: Value =
            serde_json::from_slice(&bytes).map_err(|_| anyhow!("invalid provider envelope"))?;
        ensure!(
            v["choices"][0]["finish_reason"] == "stop",
            "incomplete model output"
        );
        let content = v["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| anyhow!("missing structured output"))?;
        let mut extraction: Extraction =
            serde_json::from_str(content).map_err(|_| anyhow!("invalid extraction schema"))?;
        restore_references(&mut extraction, &references);
        let input = v["usage"]["prompt_tokens"].as_i64().unwrap_or(0).max(0);
        let output = v["usage"]["completion_tokens"].as_i64().unwrap_or(0).max(0);
        Ok(Output {
            extraction,
            usage: Usage {
                input,
                output,
                cost: (input as f64 * self.config.input_per_million
                    + output as f64 * self.config.output_per_million)
                    / 1_000_000.,
                model: self.config.model.clone(),
            },
        })
    }
}

// Short labels avoid digit-copying errors in snowflakes and UUIDs. Unknown labels
// remain unknown and are rejected by evidence validation; they are never guessed.
fn aliased_context(ctx: &Context) -> (Context, HashMap<String, String>) {
    let mut result = ctx.clone();
    let mut references = HashMap::new();
    let mut messages = HashMap::new();
    for (index, message) in result.messages.iter_mut().enumerate() {
        let alias = format!("m{}", index + 1);
        references.insert(alias.clone(), message.id.clone());
        messages.insert(message.id.clone(), alias.clone());
        message.id = alias;
    }
    for message in &mut result.messages {
        if let Some(reply) = &mut message.reply_to
            && let Some(alias) = messages.get(reply)
        {
            *reply = alias.clone();
        }
    }
    for (index, item) in result.existing.iter_mut().enumerate() {
        let alias = format!("i{}", index + 1);
        references.insert(alias.clone(), item.id.clone());
        item.id = alias;
    }
    (result, references)
}

fn restore_references(extraction: &mut Extraction, references: &HashMap<String, String>) {
    let restore = |value: &mut String| {
        if let Some(original) = references.get(value) {
            *value = original.clone();
        }
    };
    for proposal in &mut extraction.items {
        if let Some(id) = &mut proposal.existing_id {
            restore(id);
        }
        for source in &mut proposal.sources {
            restore(source);
        }
        for claim in [&mut proposal.owner, &mut proposal.requester]
            .into_iter()
            .flatten()
        {
            restore(&mut claim.message);
        }
        if let Some(due) = &mut proposal.due {
            restore(&mut due.message);
        }
    }
}

// OpenAI strict schemas require every property, including nullable fields, to be required.
fn strict_schema(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("$schema");
            if let Some(Value::Object(properties)) = map.get("properties") {
                let required = properties
                    .keys()
                    .map(|k| Value::String(k.clone()))
                    .collect();
                map.insert("required".into(), Value::Array(required));
                map.insert("additionalProperties".into(), Value::Bool(false));
            }
            for child in map.values_mut() {
                strict_schema(child);
            }
        }
        Value::Array(values) => {
            for child in values {
                strict_schema(child);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_citations_round_trip_without_guessing_unknown_references() {
        let scenario = crate::llm::mock::Mock::fixtures()
            .unwrap()
            .scenarios
            .remove(1);
        let ctx = Context {
            tenant: "demo".into(),
            channel: "202".into(),
            watermark: 2,
            messages: scenario.messages.clone(),
            existing: vec![],
        };
        let (aliased, mut refs) = aliased_context(&ctx);
        assert_eq!(aliased.messages[0].id, "m1");
        assert_eq!(aliased.messages[1].reply_to.as_deref(), Some("m1"));
        let mut proposal = scenario.proposals[0].proposal.clone();
        proposal.sources = vec!["m1".into()];
        proposal.owner.as_mut().unwrap().message = "m1".into();
        proposal.requester.as_mut().unwrap().message = "m1".into();
        proposal.due.as_mut().unwrap().message = "m1".into();
        let mut extraction = Extraction {
            items: vec![proposal],
        };
        restore_references(&mut extraction, &refs);
        crate::reconciliation::validate(&extraction.items[0], &ctx).unwrap();
        assert_eq!(
            extraction.items[0].sources,
            vec![ctx.messages[0].id.clone()]
        );
        refs.insert("i1".into(), "existing-item-uuid".into());
        extraction.items[0].existing_id = Some("i1".into());
        extraction.items[0].sources.push("m999".into());
        restore_references(&mut extraction, &refs);
        assert_eq!(
            extraction.items[0].existing_id.as_deref(),
            Some("existing-item-uuid")
        );
        assert_eq!(extraction.items[0].sources.last().unwrap(), "m999");
        assert!(crate::reconciliation::validate(&extraction.items[0], &ctx).is_err());
    }
}

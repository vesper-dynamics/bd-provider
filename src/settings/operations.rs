//! Per-request limits. Derive a temporary endpoint so packet construction,
//! trace accounting and the actual transport agree, even on cancellation.
use super::{Endpoint, MAX_OUTPUT, ReasoningEffort};
use crate::{Error, Result, error::require};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

/// Local operation with a separately configurable generation allowance.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    /// General structured planning.
    Plan,
    /// Host-built file procedure with a small model decision.
    FilePlan,
    /// A single clean attempt after reasoning exhaustion.
    PlanRetry,
    /// A direct, measured host question.
    Diagnostic,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Limit {
    output_tokens: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
}

/// Explicit overrides. An absent retry entry disables automatic planning retries.
#[derive(Clone, Default)]
pub struct OperationBudgets(BTreeMap<Operation, Limit>);

impl OperationBudgets {
    pub(super) fn parse(config: &Value) -> Result<Self> {
        let limits: BTreeMap<Operation, Limit> = serde_json::from_value(config.clone())
            .map_err(|e| Error::config(format!("invalid operation budget: {e}")))?;
        for limit in limits.values() {
            require!(
                config,
                (64..=MAX_OUTPUT).contains(&limit.output_tokens),
                "invalid operation output_tokens"
            );
            if let Some(effort) = &limit.reasoning_effort {
                require!(
                    config,
                    ReasoningEffort::parse(effort).is_some(),
                    "invalid operation reasoning_effort"
                );
            }
        }
        Ok(Self(limits))
    }

    pub(super) fn export(&self) -> Option<Value> {
        (!self.0.is_empty()).then(|| json!(self.0))
    }
}

impl Endpoint {
    /// Apply an operation cap without increasing the profile's output ceiling.
    pub fn for_operation(&self, operation: Operation) -> Self {
        let mut endpoint = self.clone();
        if let Some(limit) = self.operations.0.get(&operation) {
            endpoint.budget.output_tokens = limit.output_tokens.min(self.budget.output_tokens);
            if let Some(effort) = &limit.reasoning_effort {
                endpoint.budget.reasoning_effort = ReasoningEffort::parse(effort);
            }
        }
        endpoint
    }

    /// Charge the full first allowance, even when the provider omits usage.
    /// A second request must fit the original profile's remaining time and tokens.
    pub fn plan_retry(&self, first_tokens: usize, elapsed: Duration) -> Option<Self> {
        self.operations.0.get(&Operation::PlanRetry)?;
        let mut retry = self.for_operation(Operation::PlanRetry);
        let remaining = self.budget.output_tokens.checked_sub(first_tokens)?;
        retry.budget.output_tokens = retry.budget.output_tokens.min(remaining);
        retry.deadline = self.deadline.checked_sub(elapsed)?;
        (retry.budget.output_tokens >= 64 && !retry.deadline.is_zero()).then_some(retry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(operations: Value) -> Result<Endpoint> {
        Endpoint::parse(
            &json!({"url":"http://127.0.0.1:11434/v1","model":"a",
            "operations":operations}),
            false,
            1024,
        )
    }

    #[test]
    fn caps_survive_export_and_share_the_original_limits() -> Result<()> {
        let limits = json!({"plan":{"output_tokens":768,"reasoning_effort":"low"},
            "diagnostic":{"output_tokens":2048},"plan_retry":{"output_tokens":512}});
        let primary = local(limits.clone())?;
        assert_eq!(primary.operations.export(), Some(limits));
        let plan = primary.for_operation(Operation::Plan);
        assert_eq!(plan.budget.output_tokens, 768);
        assert_eq!(plan.budget.reasoning_effort.unwrap().as_str(), "low");
        assert!(primary.budget.reasoning_effort.is_none());
        assert_eq!(
            primary
                .for_operation(Operation::Diagnostic)
                .budget
                .output_tokens,
            1024
        );
        let retry = primary.plan_retry(768, Duration::from_secs(3)).unwrap();
        assert_eq!(retry.budget.output_tokens, 256);
        assert_eq!(retry.deadline, Duration::from_secs(177));
        assert!(primary.plan_retry(970, Duration::ZERO).is_none());
        assert!(primary.plan_retry(768, primary.deadline).is_none());
        assert!(local(json!({}))?.plan_retry(512, Duration::ZERO).is_none());
        Ok(())
    }

    #[test]
    fn reject_unusable_or_misplaced_limits() {
        for bad in [
            json!({"unknown":{"output_tokens":100}}),
            json!({"plan":{"output_tokens":63}}),
            json!({"plan":{"output_tokens":256,"reasoning_effort":"fast"}}),
            json!({"plan":{"output_tokens":512,"retry":true}}),
        ] {
            assert!(local(bad).is_err());
        }
        let worker = json!({"model":"x","url":"http://127.0.0.1:11434/v1","operations":{}});
        assert!(Endpoint::parse(&worker, true, 1024).is_err());
    }
}

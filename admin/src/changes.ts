// Labels for AI change requests' states (shared by the list and the card),
// and for why the agent is offline.

export const STATUS_LABEL: Record<string, string> = {
  open: 'Open',
  intake: 'Understanding the request',
  planned: 'Plan ready for review',
  plan_approved: 'Plan approved',
  implementing: 'Implementing',
  checks: 'Running checks',
  ready: 'Ready for review',
  approved: 'Approved',
  merged: 'Merged',
  released: 'Live',
  monitored: 'Live (healthy)',
  failed: 'Failed',
  interrupted: 'Interrupted',
  discarded: 'Discarded',
  rolled_back: 'Rolled back',
}

/** Why the agent can't take requests, by `AgentStatus.reason`. */
export const OFFLINE_REASON: Record<string, string> = {
  no_builder: 'The builder isn’t running.',
  no_provider: 'No AI provider is configured.',
  provider_failed: 'The AI provider can’t be reached.',
}

import type { DecisionProtocol } from '../types';
import { invokeOrMock } from './shared';

interface DecisionEndpointPreview {
  decisionUrl?: string;
  modelsUrl?: string;
  error?: string;
}

export interface DecisionModel {
  id: string;
  supportsAudio: boolean | null;
}

interface DecisionConnectionResult {
  ok: boolean;
  latencyMs: number;
  message?: string;
}

function unavailable(): never {
  throw new Error('Decision provider tools require the desktop app.');
}

export function previewDecisionEndpoint(protocol: DecisionProtocol, baseUrl: string) {
  return invokeOrMock<DecisionEndpointPreview>(
    'preview_decision_endpoint',
    { protocol, baseUrl },
    () => ({}),
  );
}

export function listDecisionModels(protocol: DecisionProtocol, baseUrl: string, apiKey?: string) {
  return invokeOrMock<{ models: DecisionModel[] }>(
    'list_decision_models',
    { protocol, baseUrl, apiKey },
    unavailable,
  );
}

export function testDecisionConnection(
  protocol: DecisionProtocol,
  baseUrl: string,
  model: string,
  apiKey?: string,
) {
  return invokeOrMock<DecisionConnectionResult>(
    'test_decision_connection',
    { protocol, baseUrl, model, apiKey },
    unavailable,
  );
}

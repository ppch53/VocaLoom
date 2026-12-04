import { listProviderDescriptors, type ProviderKind } from './providers';
import generated from './provider-descriptors.generated.json';

const preview = generated.llm.find((descriptor) => descriptor.providerType === 'lmstudio');
const lmstudio = (await listProviderDescriptors('llm')).find(
  (descriptor) => descriptor.providerType === 'lmstudio',
);
if (
  !preview ||
  !lmstudio ||
  Object.entries(lmstudio).some(
    ([key, value]) =>
      JSON.stringify(value) !== JSON.stringify(preview[key as keyof typeof preview]),
  )
)
  throw new Error('LM Studio preview snapshots must agree');

for (const kind of ['asr', 'llm', 'omni'] as ProviderKind[]) {
  const descriptors = await listProviderDescriptors(kind);
  if (!descriptors.length)
    throw new Error(
      `${kind}: browser preview must expose the Core provider catalog so its editor can load`,
    );
  const ids = new Set<string>();
  for (const descriptor of descriptors) {
    if (
      descriptor.kind !== kind ||
      !descriptor.providerType ||
      !descriptor.labelKey ||
      !descriptor.authRequirement
    ) {
      throw new Error(`${kind}: incomplete provider descriptor`);
    }
    if (ids.has(descriptor.providerType))
      throw new Error(`${kind}: duplicate provider ${descriptor.providerType}`);
    ids.add(descriptor.providerType);
  }
}

const asr = await listProviderDescriptors('asr');
for (const [provider, models] of [
  ['whisper', ['gpt-transcribe', 'gpt-live-transcribe', 'whisper-1', 'gpt-4o-transcribe']],
  ['gemini', ['gemini-3.5-transcribe', 'gemini-3.5-transcribe-live', 'gemini-3.8-live']],
  ['bailian', ['fun-asr-realtime-2026-02-28', 'qwen3-asr-flash-realtime', 'fun-asr-flash']],
] as const) {
  const descriptor = asr.find((entry) => entry.providerType === provider);
  if (!descriptor || !models.every((model) => descriptor.staticModels.includes(model))) {
    throw new Error(`${provider}: missing current or backward-compatible ASR models`);
  }
}
console.log('browser provider catalog exposes ASR, LLM and Omni editors');

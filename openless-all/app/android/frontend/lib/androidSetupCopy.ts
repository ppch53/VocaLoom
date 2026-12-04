const en = {
  permissions: 'Microphone & accessibility',
  permissionsDetail: 'The microphone records your voice. Accessibility enables the waveform key, input context and learned-word notices. No “display over other apps” permission is needed.',
  keyboard: 'Enable the voice keyboard',
  keyboardDetail: 'Turn on VocaLoom in Android’s input methods. Keep Gboard or your Xiaomi keyboard for typing and switch between the two when you want to speak.',
  manageKeyboard: 'Open Android input methods',
  shizuku: 'Switch back without a picker',
  shizukuDetail: 'Optional, especially useful on Xiaomi HyperOS. Start Shizuku, then authorize VocaLoom. Tap the waveform at the right edge of your typing keyboard’s suggestions to return to VocaLoom and start recording if auto-record is on.',
  nextOptional: 'Next / skip',
  services: 'Choose your cloud models',
  servicesDetail: 'Set up ASR for recognition and an LLM for text cleanup, or use one Omni model for both. You can configure these later.',
  decision: 'For automatic vocabulary learning, Settings → Advanced also supports a Decision model with an OpenAI Chat Completions (openai_chat) fallback.',
  exit: 'Leave setup for now',
  resume: 'Start again anytime in Settings → Permissions & data.',
  historyEmpty: 'No dictations yet. Open the VocaLoom keyboard and record your first one.',
};

const zh: typeof en = {
  permissions: '麦克风与无障碍',
  permissionsDetail: '麦克风用于录音。无障碍服务用于候选栏波形键、输入环境上下文和状态栏学词提示；无需开启「显示在其他应用上层」。',
  keyboard: '启用语音键盘',
  keyboardDetail: '在 Android 输入法管理中启用 VocaLoom。保留 Gboard 或小米键盘打字，想听写时切到 VocaLoom，也可随时切回。',
  manageKeyboard: '打开系统输入法管理',
  shizuku: '无需弹窗切回语音',
  shizukuDetail: '可跳过，尤其推荐小米澎湃 OS 用户尝试。先启动 Shizuku，再授权 VocaLoom。点击打字键盘候选栏右侧的波形键即可直切；开启自动开录时会立即录音。',
  nextOptional: '下一步 / 跳过',
  services: '选择云端模型',
  servicesDetail: '用 ASR 转写、LLM 润色，或使用一个 Omni 模型完成两项。也可以稍后再配置。',
  decision: '自动学词可在「设置 → 高级」配置 Decision 模型，支持 OpenAI Chat Completions（openai_chat）备用协议。',
  exit: '暂时退出引导',
  resume: '可随时在「设置 → 权限与数据」重新打开引导。',
  historyEmpty: '还没有听写记录。打开 VocaLoom 语音键盘，试着录一段。',
};

export function androidSetupCopy(language = '') {
  return /^zh(?:-|$)/i.test(language) ? zh : en;
}

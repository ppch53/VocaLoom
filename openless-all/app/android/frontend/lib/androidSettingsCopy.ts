export const androidSettingsEn = {
  advancedTitle: 'Advanced',
  androidDescriptions: {
    general: 'Adjust microphone and dictation settings.',
    inputMethod: 'Enable the VocaLoom voice keyboard and set up switching with Shizuku.',
    services: 'Choose cloud speech recognition, text models, or Omni, and manage connections.',
    appearance: 'Adjust the theme, interface language and text size.',
    privacy: 'Check microphone and accessibility access. Manage recordings, data and encrypted sync.',
    advanced: 'Configure vocabulary learning and your own sync server.',
    about: 'View the Android app version and VocaLoom updates.',
  },
  androidSearchKeywords: {
    general: 'microphone recording dictation audio text',
    inputMethod: 'IME keyboard Android Gboard HyperOS Shizuku',
    services: 'ASR LLM API channel model cloud proxy network Omni OpenAI Gemini Doubao Bailian',
    appearance: 'appearance dark light theme language font layout',
    privacy: 'permission recording history storage export E2EE encrypted sync cursor context window context',
    advanced: 'Decision openai_chat vocabulary learning self-hosted custom sync server',
    about: 'VocaLoom Android version update upgrade',
  },
};

export const androidSettingsZh = {
  advancedTitle: '高级',
  androidDescriptions: {
    general: '调整麦克风和听写设置。',
    inputMethod: '启用 VocaLoom 语音键盘，配置 Shizuku 切换。',
    services: '选择云端语音识别、文本模型或 Omni，管理服务连接。',
    appearance: '调整主题、界面语言和文字大小。',
    privacy: '检查麦克风和无障碍权限，管理录音、数据与加密同步。',
    advanced: '配置自动学词和自定义同步服务器。',
    about: '查看 Android 应用版本和 VocaLoom 更新。',
  },
  androidSearchKeywords: {
    general: '话筒 麦克风 录音 听写 输入 语音',
    inputMethod: '输入法 键盘 IME Android Gboard 小米 澎湃 Shizuku',
    services: 'ASR LLM API 云端 渠道 模型 代理 网络 Omni OpenAI Gemini 豆包 百炼',
    appearance: '外观 深色 浅色 主题 语言 字体 布局',
    privacy: '权限 历史 录音 储存 导出 E2EE 端到端 加密同步 光标上下文 窗口上下文',
    advanced: 'Decision openai_chat 学词 词典 自托管 自定义同步服务器',
    about: 'VocaLoom Android 版本 更新 升级',
  },
};

export function androidSettingsCopy(language = '') {
  return /^zh(?:-|$)/i.test(language) ? androidSettingsZh : androidSettingsEn;
}

export const metadataLanguages = {
  'zh-Hans': '简体中文',
  'zh-Hant': '繁体中文',
  en: '英语',
  ja: '日语',
  ko: '韩语',
  de: '德语',
  fr: '法语',
  es: '西班牙语',
  'es-419': '西班牙语（拉丁美洲）',
  ru: '俄语',
  'pt-BR': '葡萄牙语（巴西）',
  pt: '葡萄牙语',
  it: '意大利语',
  pl: '波兰语',
  tr: '土耳其语',
  nl: '荷兰语',
  uk: '乌克兰语',
  th: '泰语',
  vi: '越南语',
  id: '印尼语',
} as const

export function metadataLanguageName(code: string) {
  return code ? metadataLanguages[code as keyof typeof metadataLanguages] ?? code : '无'
}

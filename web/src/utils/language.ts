export const metadataLanguages = {
  'zh-Hans': '简体中文',
  'zh-Hant': '繁体中文',
  en: '英语',
  ja: '日语',
  ko: '韩语',
} as const

export function metadataLanguageName(code: string) {
  return code ? metadataLanguages[code as keyof typeof metadataLanguages] ?? code : '无'
}

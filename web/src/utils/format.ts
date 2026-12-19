export function formatSize(bytes: number) { const units = ['B', 'KB', 'MB', 'GB', 'TB']; let n = bytes, i = 0; while (n >= 1024 && i < units.length - 1) { n /= 1024; i++ } return `${i ? n.toFixed(1) : n} ${units[i]}` }
export const formatNumber = (n: number) => new Intl.NumberFormat().format(n)
export const formatTime = (time: string) => new Date(time).toLocaleString()
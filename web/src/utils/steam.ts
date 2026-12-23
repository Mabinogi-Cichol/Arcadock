import type { Launch, Proton } from '../api'

export function buildLaunchOptions(launch: Launch, proton: Proton) {
  const custom = proton.launch_options.trim()
  if (custom) return custom
  const env = Object.keys(proton.env).sort().map(key => {
    const value = proton.env[key]
    return `${key}=${/[^a-zA-Z0-9_./:-]/.test(value) || !value ? `"${value.replace(/[\\"$`]/g, '\\$&')}"` : value}`
  })
  const args = launch.args.trim()
  return env.length || args ? [...env, '%command%', ...(args ? [args] : [])].join(' ') : ''
}

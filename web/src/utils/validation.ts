import { ApiError } from '../api'

export const usernameHint = '用户名须为 2–32 位字母、数字、点、下划线或连字符，且以字母或数字开头。'
export const passwordHint = '密码长度须在 8–128 位之间。'

export function validUsername(username: string) {
  return /^[a-zA-Z0-9][a-zA-Z0-9._-]{1,31}$/.test(username)
}

export function validPassword(password: string) {
  return password.length >= 8 && password.length <= 128
}

const accountErrors: Record<string, string> = {
  INVALID_CREDENTIALS: '用户名或密码错误',
  USER_DISABLED: '该账号已被管理员禁用',
  RATE_LIMITED: '登录失败次数过多，请稍后再试',
  USERNAME_EXISTS: '该用户名已存在，请换一个用户名。',
  LAST_ADMIN_FORBIDDEN: '系统至少需要保留一个启用的超级管理员。',
  SELF_OPERATION_FORBIDDEN: '不能禁用或删除当前登录的管理员账号。',
  INVALID_USERNAME: '用户名格式无效。',
  INVALID_PASSWORD: passwordHint,
}

export function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : '网络请求失败'
}

export function accountError(error: unknown, overrides: Record<string, string> = {}, login = false) {
  if (!(error instanceof ApiError)) return errorMessage(error)
  const code = login && error.status === 401 ? 'INVALID_CREDENTIALS'
    : login && error.status === 429 ? 'RATE_LIMITED'
    : error.code
  return overrides[code] ?? accountErrors[code] ?? errorMessage(error)
}

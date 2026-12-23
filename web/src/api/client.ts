export class ApiError extends Error {
  constructor(
    public status: number,
    public code: string,
    message: string
  ) {
    super(message)
  }
}

const SKIP_UNAUTHORIZED_PATHS = new Set([
  '/auth/status',
  '/auth/login',
  '/auth/setup',
  '/auth/logout',
])

let unauthorizedHandler: (() => void) | null = null

export function setUnauthorizedHandler(handler: (() => void) | null) {
  unauthorizedHandler = handler
}

export async function request<T>(path: string, options: RequestInit = {}): Promise<T> {
  const response = await fetch(`/api/v1${path}`, {
    ...options,
    credentials: 'same-origin',
  })
  if (!response.ok) {
    let error: { code?: string; message?: string } = {}
    try {
      error = (await response.json()).error || {}
    } catch {
      // 非 JSON 错误响应无结构化错误体
    }
    const apiError = new ApiError(
      response.status,
      error.code || 'HTTP_ERROR',
      error.message || response.statusText
    )
    const barePath = path.split('?')[0]
    if (response.status === 401 && !SKIP_UNAUTHORIZED_PATHS.has(barePath)) {
      unauthorizedHandler?.()
    }
    throw apiError
  }
  return response.json() as Promise<T>
}

const jsonHeaders = { 'Content-Type': 'application/json' }
export const adminGamePath = (id: string) => `/admin/games/${encodeURIComponent(id)}`

export function sendJson<T>(path: string, method: 'POST' | 'PUT', payload: object) {
  return request<T>(path, { method, headers: jsonHeaders, body: JSON.stringify(payload) })
}

import type {
  AiStatus,
  AssistantMessage,
  BootstrapResponse,
  CatalogResponse,
  CheatsheetCategory,
  CommandRun,
  EcosystemStatus,
  InstallPlan,
  Instance,
  InstanceProgress,
  LabSettings,
  ResolvedPlanResponse,
  SuggestedCommand,
  User,
} from './types';

const TOKEN_KEY = 'drupal_lab_jwt';

export function getToken(): string | null {
  return localStorage.getItem(TOKEN_KEY);
}

export function setToken(token: string | null) {
  if (token) {
    localStorage.setItem(TOKEN_KEY, token);
  } else {
    localStorage.removeItem(TOKEN_KEY);
  }
}

async function req<T>(path: string, init: RequestInit = {}): Promise<T> {
  const token = getToken();
  const headers = new Headers(init.headers || {});
  if (!headers.has('Content-Type') && init.body) {
    headers.set('Content-Type', 'application/json');
  }
  if (token) {
    headers.set('Authorization', `Bearer ${token}`);
  }
  const resp = await fetch(`/api${path}`, { ...init, headers });
  const text = await resp.text();
  let data: unknown = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = { error: text };
  }
  if (!resp.ok) {
    const errMsg =
      data && typeof data === 'object' && 'error' in data
        ? String((data as { error: unknown }).error)
        : `HTTP ${resp.status}`;
    throw new Error(errMsg);
  }
  return data as T;
}

export const api = {
  bootstrap: () => req<BootstrapResponse>('/bootstrap'),
  devSandboxLogin: (role: 'super-admin' | 'member' = 'super-admin') =>
    req<{ token: string; user: User }>('/auth/sandbox', {
      method: 'POST',
      body: JSON.stringify({ role }),
    }),
  me: () => req<User>('/me'),
  aiStatus: () => req<AiStatus>('/ai/status'),

  getCatalog: () => req<CatalogResponse>('/catalog'),
  refreshCatalog: (ai_enrich = true) =>
    req<CatalogResponse>('/catalog/refresh', {
      method: 'POST',
      body: JSON.stringify({ ai_enrich }),
    }),
  createDistribution: (payload: Record<string, unknown>) =>
    req('/catalog/distributions', { method: 'POST', body: JSON.stringify(payload) }),
  updateDistribution: (id: number, payload: Record<string, unknown>) =>
    req(`/catalog/distributions/${id}`, { method: 'PUT', body: JSON.stringify(payload) }),
  deleteDistribution: (id: number) =>
    req(`/catalog/distributions/${id}`, { method: 'DELETE' }),

  resolvePlan: (payload: {
    prompt?: string;
    flavor?: string;
    distribution_slug?: string;
    core_major?: string;
    core_version?: string;
    php_version?: string;
    database?: string;
    site_name?: string;
    locale?: string;
  }) =>
    req<ResolvedPlanResponse>('/instances/resolve-plan', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  listInstances: () => req<Instance[]>('/instances'),
  createInstance: (payload: {
    name: string;
    plan: InstallPlan;
    ttl_hours?: number;
    deploy_now?: boolean;
    notes?: string;
    admin_user?: string;
    admin_password?: string;
  }) => req<Instance>('/instances', { method: 'POST', body: JSON.stringify(payload) }),
  getInstance: (id: number) => req<{ instance: Instance; commands: CommandRun[] }>(`/instances/${id}`),
  updateInstance: (id: number, payload: { notes?: string; extend_hours?: number }) =>
    req<Instance>(`/instances/${id}`, { method: 'PUT', body: JSON.stringify(payload) }),
  deleteInstance: (id: number) => req(`/instances/${id}`, { method: 'DELETE' }),
  instanceAction: (id: number, action: 'deploy' | 'start' | 'stop' | 'restart' | 'sync') =>
    req<Instance>(`/instances/{id}/action`.replace('{id}', String(id)), {
      method: 'POST',
      body: JSON.stringify({ action }),
    }),
  instanceLogs: (id: number) =>
    req<{ logs: string; sub_service: string; live_status: string }>(`/instances/${id}/logs`),
  instanceProgress: (id: number) => req<InstanceProgress>(`/instances/${id}/progress`),
  execCommand: (id: number, command: string) =>
    req<CommandRun>(`/instances/${id}/exec`, {
      method: 'POST',
      body: JSON.stringify({ command }),
    }),
  pollCommand: (id: number, runId: number) =>
    req<CommandRun>(`/instances/${id}/commands/${runId}`),

  getCheatsheet: () => req<{ categories: CheatsheetCategory[] }>('/assistant/cheatsheet'),
  getAssistantHistory: () => req<AssistantMessage[]>('/assistant/history'),
  clearAssistantHistory: () => req('/assistant/history', { method: 'DELETE' }),
  chatAssistant: (message: string, instance_id?: number | null) =>
    req<{ reply: string; suggested_commands: SuggestedCommand[] }>('/assistant/chat', {
      method: 'POST',
      body: JSON.stringify({ message, instance_id: instance_id || null }),
    }),

  // Super-Admin only
  getEcosystemStatus: () => req<EcosystemStatus>('/admin/ecosystem/status'),
  updateOidc: (payload: {
    client_id?: string;
    client_secret?: string;
    sync_client_id?: string;
    sync_client_secret?: string;
  }) => req('/admin/oidc', { method: 'PUT', body: JSON.stringify(payload) }),
  getSettings: () => req<LabSettings>('/admin/settings'),
  updateSettings: (payload: Record<string, unknown>) =>
    req<LabSettings>('/admin/settings', { method: 'PUT', body: JSON.stringify(payload) }),
  testCoolify: (payload?: { coolify_url?: string; coolify_api_token?: string }) =>
    req<{ ok: boolean; version: string; servers: unknown[]; projects: unknown[] }>('/admin/coolify/test', {
      method: 'POST',
      body: JSON.stringify(payload || {}),
    }),
  listUsers: () => req<User[]>('/admin/users'),
};

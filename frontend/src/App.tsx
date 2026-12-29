import React, { useEffect, useState } from 'react';
import {
  BookOpen,
  Boxes,
  Loader2,
  LogOut,
  Server,
  Settings,
  Shield,
  Sparkles,
  Terminal,
} from 'lucide-react';
import { api, getToken, setToken } from './api';
import { AssistantView } from './components/AssistantView';
import { CatalogView } from './components/CatalogView';
import { InstancesView } from './components/InstancesView';
import { SettingsView } from './components/SettingsView';
import type {
  AiStatus,
  BootstrapResponse,
  CatalogResponse,
  DesignConfig,
  Instance,
  User,
} from './types';

type Tab = 'instances' | 'catalog' | 'assistant' | 'settings';

function applyTheme(design: DesignConfig) {
  document.documentElement.setAttribute('data-theme', design.active_theme || 'obsidian-brass');
  if (design.custom_accent && /^#[0-9a-fA-F]{6}$/.test(design.custom_accent)) {
    document.documentElement.style.setProperty('--accent', design.custom_accent);
  } else {
    document.documentElement.style.removeProperty('--accent');
  }
}

export default function App() {
  const [bootstrap, setBootstrap] = useState<BootstrapResponse | null>(null);
  const [user, setUser] = useState<User | null>(null);
  const [aiStatus, setAiStatus] = useState<AiStatus | null>(null);
  const [catalog, setCatalog] = useState<CatalogResponse | null>(null);
  const [instances, setInstances] = useState<Instance[]>([]);
  const [loading, setLoading] = useState(true);
  const [ssoError, setSsoError] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>('instances');
  const [toast, setToast] = useState<{ type: 'ok' | 'err'; msg: string } | null>(null);
  const [prefill, setPrefill] = useState<{
    flavor?: string;
    distribution_slug?: string;
    core_major?: string;
    core_version?: string;
    prompt?: string;
  } | null>(null);

  const flash = (type: 'ok' | 'err', msg: string) => {
    setToast({ type, msg });
    window.setTimeout(() => setToast(null), 5000);
  };

  const loadData = async () => {
    const [ai, cat, inst] = await Promise.all([
      api.aiStatus(),
      api.getCatalog(),
      api.listInstances(),
    ]);
    setAiStatus(ai);
    setCatalog(cat);
    setInstances(inst);
  };

  useEffect(() => {
    const init = async () => {
      try {
        const params = new URLSearchParams(window.location.search);
        const ssoToken = params.get('sso_token');
        const err = params.get('sso_error');
        if (ssoToken) {
          setToken(ssoToken);
          window.history.replaceState({}, '', '/');
        }
        if (err) {
          setSsoError(err);
          window.history.replaceState({}, '', '/');
        }

        const boot = await api.bootstrap();
        setBootstrap(boot);
        applyTheme(boot.design);

        if (getToken()) {
          try {
            const me = await api.me();
            setUser(me);
            await loadData();
          } catch {
            setToken(null);
            setUser(null);
          }
        }
      } catch (e) {
        console.error('Init failed', e);
      } finally {
        setLoading(false);
      }
    };
    init();
  }, []);

  const handleSandbox = async (role: 'super-admin' | 'member') => {
    try {
      const res = await api.devSandboxLogin(role);
      setToken(res.token);
      setUser(res.user);
      setSsoError(null);
      await loadData();
    } catch (e) {
      flash('err', e instanceof Error ? e.message : 'Erreur Sandbox');
    }
  };

  const logout = () => {
    setToken(null);
    setUser(null);
    setTab('instances');
  };

  if (loading) {
    return (
      <div className="login-wrap">
        <Loader2 size={28} className="spin" />
      </div>
    );
  }

  if (!user) {
    const oussammaProv = bootstrap?.sso_providers.find((p) => p.slug === 'oussamma');
    return (
      <div className="login-wrap">
        <div className="login-card stack">
          <div className="row" style={{ justifyContent: 'center' }}>
            <div className="brand-icon">
              <Boxes size={22} />
            </div>
          </div>
          <div>
            <h1 style={{ margin: 0, fontSize: '1.5rem' }}>Drupal Lab</h1>
            <p className="muted" style={{ marginTop: '0.35rem' }}>
              lab.oussamma.tn — Sandboxes Drupal Docker sur Coolify & veille assistée par IA
            </p>
          </div>

          {ssoError && <div className="badge badge-err">Erreur SSO : {ssoError}</div>}

          <a
            href="/api/auth/sso/oussamma/start"
            className="btn btn-primary"
            style={{ width: '100%' }}
          >
            <Shield size={16} />
            {oussammaProv?.configured
              ? 'Se connecter avec oussamma.tn'
              : 'Se connecter via SSO oussamma.tn'}
          </a>

          {bootstrap?.allow_dev_sandbox && (
            <div className="row" style={{ justifyContent: 'center', marginTop: '0.5rem' }}>
              <button className="btn btn-sm" onClick={() => handleSandbox('super-admin')}>
                Sandbox Super-Admin
              </button>
              <button className="btn btn-sm" onClick={() => handleSandbox('member')}>
                Sandbox Membre
              </button>
            </div>
          )}
        </div>
        {toast && <div className={`toast ${toast.type}`}>{toast.msg}</div>}
      </div>
    );
  }

  return (
    <div className="app-shell">
      <header className="topbar">
        <div className="brand">
          <div className="brand-icon">
            <Server size={18} />
          </div>
          <div>
            <div className="brand-title">Drupal Lab</div>
            <div className="brand-sub">lab.oussamma.tn · Coolify Docker</div>
          </div>
        </div>

        <nav className="nav-tabs">
          <button
            className={`nav-tab ${tab === 'instances' ? 'active' : ''}`}
            onClick={() => setTab('instances')}
          >
            <Boxes size={15} /> Instances ({instances.length})
          </button>
          <button
            className={`nav-tab ${tab === 'catalog' ? 'active' : ''}`}
            onClick={() => setTab('catalog')}
          >
            <BookOpen size={15} /> Catalogue & Veille
          </button>
          <button
            className={`nav-tab ${tab === 'assistant' ? 'active' : ''}`}
            onClick={() => setTab('assistant')}
          >
            <Terminal size={15} /> Assistant & Commandes
          </button>
          {user.is_superadmin && (
            <button
              className={`nav-tab ${tab === 'settings' ? 'active' : ''}`}
              onClick={() => setTab('settings')}
            >
              <Settings size={15} /> Configuration
            </button>
          )}
        </nav>

        <div className="user-pill">
          {aiStatus?.available && (
            <span className="badge badge-accent">
              <Sparkles size={11} /> IA
            </span>
          )}
          <span>{user.display_name}</span>
          {user.is_superadmin && <span className="badge badge-accent">Super-Admin</span>}
          <button className="btn btn-sm" onClick={logout} title="Déconnexion">
            <LogOut size={14} />
          </button>
        </div>
      </header>

      <main className="main-content">
        {tab === 'instances' && (
          <InstancesView
            user={user}
            aiStatus={aiStatus}
            catalog={catalog}
            instances={instances}
            prefill={prefill}
            onClearPrefill={() => setPrefill(null)}
            onReload={loadData}
            flash={flash}
          />
        )}
        {tab === 'catalog' && (
          <CatalogView
            user={user}
            catalog={catalog}
            onReload={loadData}
            onLaunchFromCatalog={(p) => {
              setPrefill(p);
              setTab('instances');
            }}
            flash={flash}
          />
        )}
        {tab === 'assistant' && (
          <AssistantView aiStatus={aiStatus} instances={instances} flash={flash} />
        )}
        {tab === 'settings' && user.is_superadmin && (
          <SettingsView flash={flash} onReload={loadData} />
        )}
      </main>

      {toast && <div className={`toast ${toast.type}`}>{toast.msg}</div>}
    </div>
  );
}

import React, { useEffect, useState } from 'react';
import { CheckCircle2, Copy, KeyRound, Loader2, Save, Server, Users } from 'lucide-react';
import { api } from '../api';
import type { EcosystemStatus, LabSettings, User } from '../types';

interface Props {
  flash: (type: 'ok' | 'err', msg: string) => void;
  onReload: () => Promise<void>;
}

interface CoolifyServer {
  uuid: string;
  name: string;
  ip?: string;
}

interface CoolifyProject {
  uuid: string;
  name: string;
}

export const SettingsView: React.FC<Props> = ({ flash, onReload }) => {
  const [settings, setSettings] = useState<LabSettings | null>(null);
  const [eco, setEco] = useState<EcosystemStatus | null>(null);
  const [users, setUsers] = useState<User[]>([]);
  const [coolifyToken, setCoolifyToken] = useState('');
  const [servers, setServers] = useState<CoolifyServer[]>([]);
  const [projects, setProjects] = useState<CoolifyProject[]>([]);
  const [coolifyVer, setCoolifyVer] = useState('');
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);

  const [loginCid, setLoginCid] = useState('');
  const [loginCsec, setLoginCsec] = useState('');
  const [syncCid, setSyncCid] = useState('');
  const [syncCsec, setSyncCsec] = useState('');

  const load = async () => {
    try {
      const [s, e, u] = await Promise.all([
        api.getSettings(),
        api.getEcosystemStatus(),
        api.listUsers(),
      ]);
      setSettings(s);
      setEco(e);
      setUsers(u);
      setLoginCid(e.oidc_client_id || '');
      setSyncCid(e.sync_client_id || '');
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Erreur chargement configuration');
    }
  };

  useEffect(() => {
    load();
  }, []);

  const handleTestCoolify = async () => {
    if (!settings) return;
    setTesting(true);
    try {
      const res = await api.testCoolify({
        coolify_url: settings.coolify_url,
        coolify_api_token: coolifyToken || undefined,
      });
      setCoolifyVer(res.version);
      setServers((res.servers as CoolifyServer[]) || []);
      setProjects((res.projects as CoolifyProject[]) || []);
      flash('ok', `Coolify v${res.version} connecté !`);
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Échec connexion Coolify');
    } finally {
      setTesting(false);
    }
  };

  const handleSaveSettings = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!settings) return;
    setSaving(true);
    try {
      const updated = await api.updateSettings({
        ...settings,
        coolify_api_token: coolifyToken || undefined,
      });
      setSettings(updated);
      setCoolifyToken('');
      await onReload();
      flash('ok', 'Configuration Coolify & Lab enregistrée.');
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Erreur sauvegarde');
    } finally {
      setSaving(false);
    }
  };

  const handleSaveOidc = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      await api.updateOidc({
        client_id: loginCid,
        client_secret: loginCsec || undefined,
        sync_client_id: syncCid,
        sync_client_secret: syncCsec || undefined,
      });
      setLoginCsec('');
      setSyncCsec('');
      await load();
      await onReload();
      flash('ok', 'Clients OIDC mis à jour & synchronisation IA rafraîchie.');
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Erreur OIDC');
    }
  };

  if (!settings) {
    return (
      <div className="card">
        <Loader2 size={18} className="spin" /> Chargement de la configuration Super-Admin…
      </div>
    );
  }

  return (
    <div className="stack">
      <div className="section-head">
        <div>
          <h1>Configuration Super-Admin</h1>
          <p className="muted">
            Clé API Coolify (chiffrée AES-256), SSO & Config IA oussamma.tn, quotas et veille automatique.
          </p>
        </div>
      </div>

      <form className="card stack" onSubmit={handleSaveSettings}>
        <div className="row" style={{ justifyContent: 'space-between' }}>
          <div className="row">
            <Server size={18} />
            <h2 style={{ margin: 0, fontSize: '1.1rem' }}>Coolify & Domaine</h2>
          </div>
          {settings.coolify_token_configured && (
            <span className="badge badge-ok">
              <CheckCircle2 size={13} /> Clé API enregistrée
            </span>
          )}
        </div>

        <div className="grid-2">
          <label className="field">
            URL Coolify
            <input
              type="url"
              value={settings.coolify_url}
              onChange={(e) => setSettings({ ...settings, coolify_url: e.target.value })}
            />
          </label>
          <label className="field">
            Clé API Coolify {settings.coolify_token_configured ? '(laisser vide pour conserver)' : ''}
            <input
              type="password"
              placeholder={settings.coolify_token_configured ? '••••••••••••' : 'Bearer token Coolify'}
              value={coolifyToken}
              onChange={(e) => setCoolifyToken(e.target.value)}
            />
          </label>
        </div>

        <div className="row">
          <button type="button" className="btn btn-sm" disabled={testing} onClick={handleTestCoolify}>
            {testing ? <Loader2 size={14} className="spin" /> : <Server size={14} />}
            Tester & charger serveurs / projets
          </button>
          {coolifyVer && <span className="badge badge-ok">Coolify {coolifyVer}</span>}
        </div>

        <div className="grid-3">
          <label className="field">
            Serveur cible (auto si vide)
            {servers.length > 0 ? (
              <select
                value={settings.coolify_server_uuid}
                onChange={(e) => setSettings({ ...settings, coolify_server_uuid: e.target.value })}
              >
                <option value="">— Automatique (localhost) —</option>
                {servers.map((s) => (
                  <option key={s.uuid} value={s.uuid}>
                    {s.name} ({s.uuid})
                  </option>
                ))}
              </select>
            ) : (
              <input
                type="text"
                placeholder="Automatique au déploiement"
                value={settings.coolify_server_uuid}
                onChange={(e) => setSettings({ ...settings, coolify_server_uuid: e.target.value })}
              />
            )}
          </label>

          <label className="field">
            Projet cible (auto : drupal-lab)
            {projects.length > 0 ? (
              <select
                value={settings.coolify_project_uuid}
                onChange={(e) => setSettings({ ...settings, coolify_project_uuid: e.target.value })}
              >
                <option value="">— Auto-créer « drupal-lab » —</option>
                {projects.map((p) => (
                  <option key={p.uuid} value={p.uuid}>
                    {p.name} ({p.uuid})
                  </option>
                ))}
              </select>
            ) : (
              <input
                type="text"
                placeholder="Auto-création projet drupal-lab"
                value={settings.coolify_project_uuid}
                onChange={(e) => setSettings({ ...settings, coolify_project_uuid: e.target.value })}
              />
            )}
          </label>

          <label className="field">
            Domaine wildcard des instances
            <input
              type="text"
              placeholder="lab.oussamma.tn"
              value={settings.base_domain}
              onChange={(e) => setSettings({ ...settings, base_domain: e.target.value })}
            />
          </label>
        </div>

        <div className="grid-3">
          <label className="field">
            TTL par défaut (heures)
            <input
              type="number"
              min={1}
              value={settings.default_ttl_hours}
              onChange={(e) =>
                setSettings({ ...settings, default_ttl_hours: Number(e.target.value) })
              }
            />
          </label>
          <label className="field">
            Max instances / utilisateur
            <input
              type="number"
              min={1}
              value={settings.max_instances_per_user}
              onChange={(e) =>
                setSettings({ ...settings, max_instances_per_user: Number(e.target.value) })
              }
            />
          </label>
          <label className="field">
            Max instances totales
            <input
              type="number"
              min={1}
              value={settings.max_instances_total}
              onChange={(e) =>
                setSettings({ ...settings, max_instances_total: Number(e.target.value) })
              }
            />
          </label>
        </div>

        <div className="row" style={{ gap: '1.25rem' }}>
          <label className="row" style={{ cursor: 'pointer', fontSize: '0.88rem' }}>
            <input
              type="checkbox"
              checked={settings.members_can_create}
              onChange={(e) => setSettings({ ...settings, members_can_create: e.target.checked })}
            />
            Autoriser tous les comptes à créer des instances
          </label>
          <label className="row" style={{ cursor: 'pointer', fontSize: '0.88rem' }}>
            <input
              type="checkbox"
              checked={settings.members_can_use_ai}
              onChange={(e) => setSettings({ ...settings, members_can_use_ai: e.target.checked })}
            />
            Autoriser les membres à utiliser l’IA
          </label>
          <label className="row" style={{ cursor: 'pointer', fontSize: '0.88rem' }}>
            <input
              type="checkbox"
              checked={settings.catalog_auto_refresh}
              onChange={(e) => setSettings({ ...settings, catalog_auto_refresh: e.target.checked })}
            />
            Mise à jour auto du catalogue ({settings.catalog_refresh_hours}h)
          </label>
        </div>

        <div className="row">
          <button type="submit" className="btn btn-primary" disabled={saving}>
            {saving ? <Loader2 size={15} className="spin" /> : <Save size={15} />}
            Enregistrer la configuration
          </button>
        </div>
      </form>

      <form className="card stack" onSubmit={handleSaveOidc}>
        <div className="row" style={{ justifyContent: 'space-between' }}>
          <div className="row">
            <KeyRound size={18} />
            <h2 style={{ margin: 0, fontSize: '1.1rem' }}>SSO & Config IA oussamma.tn</h2>
          </div>
          {eco && (
            <span className={`badge ${eco.ai.enabled ? 'badge-ok' : 'badge-warn'}`}>
              {eco.ai.enabled
                ? `IA synchronisée : ${eco.ai.provider} (${eco.ai.model})`
                : 'IA non synchronisée'}
            </span>
          )}
        </div>

        {eco && (
          <div className="card-elevated stack" style={{ gap: '0.35rem' }}>
            <div className="row" style={{ justifyContent: 'space-between' }}>
              <span className="muted">Source : {eco.source}</span>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => {
                  navigator.clipboard.writeText(eco.redirect_uri);
                  flash('ok', 'URI de redirection copiée.');
                }}
              >
                <Copy size={12} /> Copier Redirect URI
              </button>
            </div>
            <code className="mono" style={{ fontSize: '0.78rem' }}>
              {eco.redirect_uri}
            </code>
          </div>
        )}

        <div className="grid-2">
          <label className="field">
            Client OIDC Connexion (tous comptes autorisés) — Client ID
            <input
              type="text"
              value={loginCid}
              onChange={(e) => setLoginCid(e.target.value)}
            />
          </label>
          <label className="field">
            Client OIDC Connexion — Client Secret
            <input
              type="password"
              placeholder={eco?.oidc_configured ? '••••••••••••' : 'Secret'}
              value={loginCsec}
              onChange={(e) => setLoginCsec(e.target.value)}
            />
          </label>
          <label className="field">
            Client OIDC Sync IA (strictement super-admin sur oussamma.tn) — Client ID
            <input
              type="text"
              placeholder="Optionnel si le client ci-dessus est déjà super-admin"
              value={syncCid}
              onChange={(e) => setSyncCid(e.target.value)}
            />
          </label>
          <label className="field">
            Client OIDC Sync IA — Client Secret
            <input
              type="password"
              placeholder={eco?.sync_client_configured ? '••••••••••••' : 'Secret'}
              value={syncCsec}
              onChange={(e) => setSyncCsec(e.target.value)}
            />
          </label>
        </div>

        <div className="row">
          <button type="submit" className="btn btn-primary btn-sm">
            <Save size={14} /> Mettre à jour SSO & Resynchroniser IA
          </button>
        </div>
      </form>

      <div className="card stack">
        <div className="row">
          <Users size={18} />
          <h2 style={{ margin: 0, fontSize: '1.1rem' }}>Comptes connectés ({users.length})</h2>
        </div>
        {users.map((u) => (
          <div
            key={u.id}
            className="row"
            style={{
              justifyContent: 'space-between',
              padding: '0.4rem 0',
              borderBottom: '1px solid var(--border-subtle)',
            }}
          >
            <div>
              <strong>{u.display_name}</strong>{' '}
              <span className="muted">({u.email})</span>
            </div>
            <div className="row">
              {u.roles.map((r) => (
                <span key={r} className={`badge ${r === 'super-admin' ? 'badge-accent' : ''}`}>
                  {r}
                </span>
              ))}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
};

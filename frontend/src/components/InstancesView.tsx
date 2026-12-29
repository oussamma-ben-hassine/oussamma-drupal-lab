import React, { useEffect, useState } from 'react';
import {
  Clock,
  Copy,
  ExternalLink,
  Loader2,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Sparkles,
  Square,
  Terminal,
  Trash2,
  X,
} from 'lucide-react';
import { api } from '../api';
import type {
  AiStatus,
  CatalogResponse,
  CommandRun,
  InstallPlan,
  Instance,
  InstanceProgress,
  User,
} from '../types';

interface Props {
  user: User;
  aiStatus: AiStatus | null;
  catalog: CatalogResponse | null;
  instances: Instance[];
  prefill: { flavor?: string; distribution_slug?: string; core_major?: string; core_version?: string; prompt?: string } | null;
  onClearPrefill: () => void;
  onReload: () => Promise<void>;
  flash: (type: 'ok' | 'err', msg: string) => void;
}

const EMPTY_PLAN: InstallPlan = {
  flavor: 'core',
  distribution_slug: '',
  composer_package: 'drupal/recommended-project',
  composer_constraint: '^11',
  php_version: '8.4',
  database: 'mariadb',
  profile: 'standard',
  site_name: 'Drupal Lab',
  locale: 'fr',
  composer_require: [],
  modules: [],
  recipes: [],
  pre_commands: [],
  drush_commands: [],
  warnings: [],
  explanation: '',
  ai_resolved: false,
};

function statusBadge(status: string) {
  if (status.includes('running')) return <span className="badge badge-ok">En ligne</span>;
  if (status === 'deploying') return <span className="badge badge-warn">Déploiement…</span>;
  if (status === 'error') return <span className="badge badge-err">Erreur</span>;
  if (status === 'stopped' || status.includes('exited')) return <span className="badge">Arrêtée</span>;
  return <span className="badge">{status}</span>;
}

export const InstancesView: React.FC<Props> = ({
  user,
  aiStatus,
  catalog,
  instances,
  prefill,
  onClearPrefill,
  onReload,
  flash,
}) => {
  const [showCreate, setShowCreate] = useState(false);
  const [name, setName] = useState('');
  const [prompt, setPrompt] = useState('');
  const [flavor, setFlavor] = useState<'core' | 'distribution'>('core');
  const [coreMajor, setCoreMajor] = useState('11');
  const [coreVersion, setCoreVersion] = useState('');
  const coreReleases = (catalog?.releases || []).filter((release) =>
    release.version.startsWith(`${coreMajor}.`)
  );
  const [distSlug, setDistSlug] = useState('drupal-cms');
  const [phpVersion, setPhpVersion] = useState('');
  const [database, setDatabase] = useState('mariadb');
  const [ttlHours, setTtlHours] = useState(48);
  const [adminUser, setAdminUser] = useState('admin');
  const [adminPassword, setAdminPassword] = useState('');
  const [deployNow, setDeployNow] = useState(true);

  const [plan, setPlan] = useState<InstallPlan>(EMPTY_PLAN);
  const [previewCompose, setPreviewCompose] = useState('');
  const [resolving, setResolving] = useState(false);
  const [creating, setCreating] = useState(false);
  const [progressMap, setProgressMap] = useState<Record<number, InstanceProgress>>({});

  // Drawer state
  const [selected, setSelected] = useState<Instance | null>(null);
  const [drawerTab, setDrawerTab] = useState<'info' | 'logs' | 'terminal' | 'compose'>('info');
  const [commands, setCommands] = useState<CommandRun[]>([]);
  const [logs, setLogs] = useState('');
  const [loadingLogs, setLoadingLogs] = useState(false);
  const [cmdInput, setCmdInput] = useState('vendor/bin/drush status');
  const [runningCmd, setRunningCmd] = useState(false);
  const [notesDraft, setNotesDraft] = useState('');
  const [busyId, setBusyId] = useState<number | null>(null);

  useEffect(() => {
    const deployingIds = instances
      .filter((i) => i.status === 'deploying' && i.coolify_service_uuid)
      .map((i) => i.id);
    if (deployingIds.length === 0) return;

    let cancelled = false;
    const poll = async () => {
      let anyReady = false;
      for (const id of deployingIds) {
        try {
          const p = await api.instanceProgress(id);
          if (cancelled) return;
          setProgressMap((prev) => ({ ...prev, [id]: p }));
          if (p.ready || p.status !== 'deploying') {
            anyReady = true;
          }
        } catch {
          // ignore transient poll error
        }
      }
      if (anyReady && !cancelled) {
        await onReload();
      }
    };

    poll();
    const timer = window.setInterval(poll, 4000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [instances, onReload]);

  useEffect(() => {
    if (!prefill) return;
    setShowCreate(true);
    if (prefill.flavor === 'distribution') {
      setFlavor('distribution');
      if (prefill.distribution_slug) setDistSlug(prefill.distribution_slug);
      setName(prefill.distribution_slug || 'drupal-dist');
    } else {
      setFlavor('core');
      if (prefill.core_major) setCoreMajor(prefill.core_major);
      setName(`drupal-${prefill.core_major || '11'}`);
    }
    setCoreVersion(prefill.core_version || '');
    setPrompt(prefill.prompt || '');
    setPhpVersion('');
    onClearPrefill();
  }, [prefill, onClearPrefill]);

  const planRequest = (siteName: string) => ({
    prompt,
    flavor,
    distribution_slug: flavor === 'distribution' ? distSlug : undefined,
    core_major: flavor === 'core' ? coreMajor : undefined,
    core_version: flavor === 'core' ? coreVersion || undefined : undefined,
    php_version: phpVersion || undefined,
    database,
    site_name: siteName,
  });

  // Reuse a preview only while all the inputs match.
  const [previewKey, setPreviewKey] = useState('');
  const effectiveName =
    name.trim() ||
    (flavor === 'distribution' ? distSlug || 'drupal-dist' : `drupal-${coreVersion || coreMajor}`);
  const request = planRequest(effectiveName);
  const requestKey = JSON.stringify(request);

  const handleResolvePlan = async () => {
    setResolving(true);
    try {
      const res = await api.resolvePlan(request);
      setPreviewKey(requestKey);
      setPlan(res.plan);
      setPreviewCompose(res.compose);
      flash('ok', res.plan.ai_resolved ? 'Plan résolu par l’IA.' : 'Plan d’installation prêt.');
    } catch (e) {
      flash('err', e instanceof Error ? e.message : 'Erreur résolution');
    } finally {
      setResolving(false);
    }
  };

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    setCreating(true);
    try {
      const finalPlan = plan.explanation && previewKey === requestKey
        ? plan
        : (await api.resolvePlan(request)).plan;
      const created = await api.createInstance({
        name: effectiveName,
        plan: finalPlan,
        ttl_hours: ttlHours,
        deploy_now: deployNow,
        admin_user: adminUser.trim() || undefined,
        admin_password: adminPassword.trim() || undefined,
      });
      setShowCreate(false);
      setName('');
      setPrompt('');
      setAdminPassword('');
      setPlan(EMPTY_PLAN);
      setPreviewCompose('');
      await onReload();
      openDrawer(created);
      flash(
        created.last_error ? 'err' : 'ok',
        created.last_error
          ? created.last_error
          : deployNow ? `Instance ${created.slug} lancée sur Coolify.` : 'Brouillon enregistré.'
      );
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Erreur création');
    } finally {
      setCreating(false);
    }
  };

  const openDrawer = async (inst: Instance) => {
    setSelected(inst);
    setNotesDraft(inst.notes || '');
    setDrawerTab('info');
    setLogs('');
    try {
      const detail = await api.getInstance(inst.id);
      setSelected(detail.instance);
      setCommands(detail.commands);
    } catch {
      setCommands([]);
    }
  };

  const handleAction = async (inst: Instance, action: 'deploy' | 'start' | 'stop' | 'restart' | 'sync') => {
    setBusyId(inst.id);
    try {
      const updated = await api.instanceAction(inst.id, action);
      await onReload();
      if (selected?.id === inst.id) setSelected(updated);
      flash('ok', `Action « ${action} » exécutée.`);
    } catch (e) {
      flash('err', e instanceof Error ? e.message : 'Erreur action Coolify');
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (inst: Instance) => {
    if (!window.confirm(`Supprimer l'instance « ${inst.name} » et sa stack Coolify ?`)) return;
    setBusyId(inst.id);
    try {
      await api.deleteInstance(inst.id);
      if (selected?.id === inst.id) setSelected(null);
      await onReload();
      flash('ok', 'Instance supprimée.');
    } catch (e) {
      flash('err', e instanceof Error ? e.message : 'Erreur suppression');
    } finally {
      setBusyId(null);
    }
  };

  const fetchLogs = async (id: number) => {
    setLoadingLogs(true);
    try {
      const res = await api.instanceLogs(id);
      setLogs(res.logs || '(Aucun log pour le moment)');
    } catch (e) {
      setLogs(e instanceof Error ? e.message : 'Erreur lecture logs');
    } finally {
      setLoadingLogs(false);
    }
  };

  const handleExec = async (cmdOverride?: string) => {
    if (!selected) return;
    const command = (cmdOverride ?? cmdInput).trim();
    if (!command) return;
    setRunningCmd(true);
    try {
      const run = await api.execCommand(selected.id, command);
      setCommands((prev) => [run, ...prev]);
      flash('ok', run.status === 'running' ? 'Commande lancée en arrière-plan…' : 'Commande terminée.');
    } catch (e) {
      flash('err', e instanceof Error ? e.message : 'Erreur exécution');
    } finally {
      setRunningCmd(false);
    }
  };

  const pollRun = async (run: CommandRun) => {
    if (!selected) return;
    try {
      const updated = await api.pollCommand(selected.id, run.id);
      setCommands((prev) => prev.map((c) => (c.id === run.id ? updated : c)));
    } catch (e) {
      flash('err', e instanceof Error ? e.message : 'Erreur rafraîchissement');
    }
  };

  const saveNotes = async (extendHours?: number) => {
    if (!selected) return;
    try {
      const updated = await api.updateInstance(selected.id, {
        notes: notesDraft,
        extend_hours: extendHours,
      });
      setSelected(updated);
      await onReload();
      flash('ok', extendHours && updated.expires_at
        ? `Nouvelle échéance : ${new Date(updated.expires_at).toLocaleString('fr-FR')}.`
        : 'Notes enregistrées.');
    } catch (e) {
      flash('err', e instanceof Error ? e.message : 'Erreur sauvegarde');
    }
  };

  const copy = (txt: string) => {
    navigator.clipboard.writeText(txt);
    flash('ok', 'Copié dans le presse-papiers.');
  };

  return (
    <div className="stack">
      <div className="section-head">
        <div>
          <h1>Environnements Drupal Docker</h1>
          <p className="muted">
            Lancez des sandboxes Drupal (Core 10/11/12 ou Distributions) déployées à la demande sur Coolify.
          </p>
        </div>
        <div className="row">
          <button className="btn" onClick={() => onReload()}>
            <RefreshCw size={15} /> Actualiser
          </button>
          <button className="btn btn-primary" onClick={() => setShowCreate((v) => !v)}>
            <Plus size={16} /> Nouvelle instance
          </button>
        </div>
      </div>

      {showCreate && (
        <form className="card stack" onSubmit={handleCreate}>
          <div className="row" style={{ justifyContent: 'space-between' }}>
            <h2 style={{ margin: 0, fontSize: '1.1rem' }}>Créer un environnement Drupal</h2>
            <button type="button" className="btn btn-sm" onClick={() => setShowCreate(false)}>
              <X size={14} /> Fermer
            </button>
          </div>

          <div className="card-elevated stack">
            <div className="row" style={{ justifyContent: 'space-between' }}>
              <span className="badge badge-accent">
                <Sparkles size={13} /> Résolution IA (Backoffice oussamma.tn)
              </span>
              {aiStatus && (
                <span className="muted">
                  {aiStatus.available
                    ? `${aiStatus.provider} · ${aiStatus.model}`
                    : 'IA inactive (mode standard utilisé)'}
                </span>
              )}
            </div>
            <label className="field">
              {flavor === 'core' && coreVersion
                ? 'Préférence de profil (facultatif)'
                : 'Décrivez ce que vous voulez tester (facultatif)'}
              <textarea
                rows={2}
                placeholder={flavor === 'core' && coreVersion
                  ? 'Un site minimal ou une installation standard'
                  : 'Ex. Drupal 11 avec Webform sur PostgreSQL'}
                value={prompt}
                onChange={(e) => setPrompt(e.target.value)}
              />
            </label>
            <div className="row">
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={resolving || creating}
                onClick={() => handleResolvePlan()}
              >
                {resolving ? <Loader2 size={14} className="spin" /> : <Sparkles size={14} />}
                Résoudre la méthode d’installation
              </button>
              <span className="muted">
                À la création, le backend sollicite l’IA configurée pour préparer l’installation.
              </span>
            </div>
          </div>

          <div className="grid-3">
            <label className="field">
              Nom de l’instance (optionnel)
              <input
                type="text"
                placeholder="ex: test-d11-webform (auto si vide)"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>

            <label className="field">
              Type
              <select
                value={flavor}
                onChange={(e) => setFlavor(e.target.value as 'core' | 'distribution')}
              >
                <option value="core">Drupal Core</option>
                <option value="distribution">Distribution</option>
              </select>
            </label>

            {flavor === 'core' ? (
              <label className="field">
                Branche Core
                <select value={coreMajor} onChange={(e) => {
                  setCoreMajor(e.target.value);
                  setCoreVersion('');
                }}>
                  {(catalog?.branches.length
                    ? catalog.branches
                    : [
                        { major: '12', latest: '12.0' },
                        { major: '11', latest: '11.5' },
                        { major: '10', latest: '10.6' },
                      ]
                  ).map((b) => (
                    <option key={b.major} value={b.major}>
                      Drupal {b.major} (dernière : {b.latest})
                    </option>
                  ))}
                </select>
              </label>
            ) : (
              <label className="field">
                Distribution
                <select value={distSlug} onChange={(e) => setDistSlug(e.target.value)}>
                  {(catalog?.distributions || []).map((d) => (
                    <option key={d.slug} value={d.slug}>
                      {d.name} {d.latest_version ? `(${d.latest_version})` : ''}
                    </option>
                  ))}
                </select>
              </label>
            )}

            {flavor === 'core' && (
              <label className="field">
                Version Drupal
                <select value={coreVersion} onChange={(e) => setCoreVersion(e.target.value)}>
                  <option value="">Dernière version compatible de la branche</option>
                  {coreVersion && !coreReleases.some((release) => release.version === coreVersion) && (
                    <option value={coreVersion}>{coreVersion}</option>
                  )}
                  {coreReleases.map((release) => (
                    <option key={release.version} value={release.version}>{release.version}</option>
                  ))}
                </select>
              </label>
            )}

            <label className="field">
              PHP (conteneur Apache)
              <select value={phpVersion} onChange={(e) => setPhpVersion(e.target.value)}>
                <option value="">Automatique</option>
                <option value="8.5">PHP 8.5</option>
                <option value="8.4">PHP 8.4</option>
                <option value="8.3">PHP 8.3</option>
              </select>
            </label>

            <label className="field">
              Base de données
              <select value={database} onChange={(e) => setDatabase(e.target.value)}>
                <option value="mariadb">MariaDB 11</option>
                <option value="postgres">PostgreSQL 16</option>
                <option value="sqlite">SQLite (léger)</option>
              </select>
            </label>

            <label className="field">
              Expiration (TTL en heures)
              <input
                type="number"
                min={user.is_superadmin ? 0 : 1}
                max={720}
                value={ttlHours}
                onChange={(e) => setTtlHours(Number(e.target.value))}
              />
            </label>

            <label className="field">
              Login admin Drupal
              <input
                type="text"
                placeholder="admin"
                value={adminUser}
                onChange={(e) => setAdminUser(e.target.value)}
              />
            </label>

            <label className="field">
              Mot de passe admin (auto si vide)
              <input
                type="text"
                placeholder="Généré automatiquement si vide"
                value={adminPassword}
                onChange={(e) => setAdminPassword(e.target.value)}
              />
            </label>
          </div>

          {plan.explanation && previewKey === requestKey && (
            <div className="card-elevated stack">
              <div className="row" style={{ justifyContent: 'space-between' }}>
                <strong>Plan d’installation résolu</strong>
                <span className="badge badge-accent mono">
                  {plan.composer_package} {plan.composer_constraint}
                </span>
              </div>
              <p style={{ margin: 0 }}>{plan.explanation}</p>
              <div className="row">
                <span className="badge">PHP {plan.php_version}</span>
                <span className="badge">DB: {plan.database}</span>
                <span className="badge">Profil: {plan.profile}</span>
                {plan.composer_require.map((r) => (
                  <span key={r} className="badge badge-ok mono">
                    +{r}
                  </span>
                ))}
                {plan.recipes.map((r) => (
                  <span key={r} className="badge badge-accent mono">
                    recipe:{r}
                  </span>
                ))}
              </div>
              {plan.warnings.length > 0 && (
                <div className="badge badge-warn">{plan.warnings.join(' · ')}</div>
              )}
              {previewCompose && (
                <details>
                  <summary className="muted" style={{ cursor: 'pointer' }}>
                    Voir le docker-compose.yml généré
                  </summary>
                  <pre className="code-box" style={{ marginTop: '0.5rem' }}>
                    {previewCompose}
                  </pre>
                </details>
              )}
            </div>
          )}

          <div className="row" style={{ justifyContent: 'space-between' }}>
            <label className="row" style={{ cursor: 'pointer', fontSize: '0.88rem' }}>
              <input
                type="checkbox"
                checked={deployNow}
                onChange={(e) => setDeployNow(e.target.checked)}
              />
              Déployer immédiatement sur Coolify
            </label>
            <button type="submit" className="btn btn-primary" disabled={creating || resolving}>
              {creating ? <Loader2 size={15} className="spin" /> : <Play size={15} />}
              {deployNow ? 'Lancer sur Coolify' : 'Enregistrer en brouillon'}
            </button>
          </div>
        </form>
      )}

      {instances.length === 0 ? (
        <div className="card" style={{ textAlign: 'center', padding: '2.5rem 1rem' }}>
          <p className="muted" style={{ marginBottom: '1rem' }}>
            Aucune instance Drupal pour le moment. Créez votre premier environnement de veille !
          </p>
          <button className="btn btn-primary" onClick={() => setShowCreate(true)}>
            <Plus size={16} /> Lancer une instance
          </button>
        </div>
      ) : (
        <div className="grid-2">
          {instances.map((inst) => (
            <div key={inst.id} className="card stack">
              <div className="row" style={{ justifyContent: 'space-between' }}>
                <div>
                  <strong style={{ fontSize: '1.05rem' }}>{inst.name}</strong>
                  <div className="muted mono" style={{ fontSize: '0.78rem' }}>
                    {inst.plan.composer_package} {inst.plan.composer_constraint} · PHP{' '}
                    {inst.plan.php_version} · {inst.plan.database}
                  </div>
                </div>
                {statusBadge(inst.status)}
              </div>

              <div className="row" style={{ fontSize: '0.82rem' }}>
                <a href={inst.url} target="_blank" rel="noreferrer" className="row">
                  {inst.url} <ExternalLink size={13} />
                </a>
              </div>

              {inst.status === 'deploying' && (
                <div className="card-elevated stack" style={{ gap: '0.45rem', padding: '0.75rem' }}>
                  <div className="row" style={{ justifyContent: 'space-between', fontSize: '0.8rem' }}>
                    <span className="row">
                      <Loader2 size={13} className="spin" />
                      <strong>{progressMap[inst.id]?.stage || 'Initialisation du conteneur Docker…'}</strong>
                    </span>
                    <span className="mono badge badge-accent">
                      {progressMap[inst.id]?.percent ?? 15}%
                    </span>
                  </div>
                  <div className="progress-track">
                    <div
                      className="progress-fill"
                      style={{ width: `${progressMap[inst.id]?.percent ?? 15}%` }}
                    />
                  </div>
                  {progressMap[inst.id]?.logs_tail && (
                    <details>
                      <summary className="muted" style={{ cursor: 'pointer', fontSize: '0.75rem' }}>
                        Voir la progression en direct
                      </summary>
                      <pre className="code-box" style={{ marginTop: '0.4rem', maxHeight: 160 }}>
                        {progressMap[inst.id].logs_tail}
                      </pre>
                    </details>
                  )}
                </div>
              )}

              {inst.last_error && (
                <div className="badge badge-err" style={{ borderRadius: 8, padding: '0.45rem 0.65rem' }}>
                  {inst.last_error}
                </div>
              )}

              <div className="row" style={{ justifyContent: 'space-between', fontSize: '0.78rem' }}>
                <span className="row muted">
                  Admin: <code className="mono">{inst.admin_user}</code> /{' '}
                  <code className="mono">{inst.admin_password}</code>
                  <button
                    type="button"
                    className="btn btn-sm"
                    style={{ padding: '0.15rem 0.4rem' }}
                    onClick={() => copy(`${inst.admin_user} / ${inst.admin_password}`)}
                    title="Copier les identifiants admin"
                  >
                    <Copy size={11} />
                  </button>
                </span>
                {inst.expires_at && (
                  <span className="muted row">
                    <Clock size={12} /> Expire {new Date(inst.expires_at).toLocaleString('fr-FR')}
                  </span>
                )}
              </div>

              <div className="row" style={{ justifyContent: 'space-between' }}>
                <div className="row">
                  <button
                    className="btn btn-sm"
                    onClick={() => openDrawer(inst)}
                    title="Terminal, logs et détails"
                  >
                    <Terminal size={14} /> Gérer
                  </button>
                  {inst.coolify_service_uuid ? (
                    <>
                      <button
                        className="btn btn-sm"
                        disabled={busyId === inst.id}
                        onClick={() =>
                          handleAction(inst, inst.status === 'stopped' ? 'start' : 'stop')
                        }
                      >
                        {inst.status === 'stopped' ? <Play size={13} /> : <Square size={13} />}
                        {inst.status === 'stopped' ? 'Démarrer' : 'Stop'}
                      </button>
                      <button
                        className="btn btn-sm"
                        disabled={busyId === inst.id}
                        onClick={() => handleAction(inst, 'sync')}
                        title="Synchroniser le statut Coolify"
                      >
                        <RefreshCw size={13} />
                      </button>
                    </>
                  ) : (
                    <button
                      className="btn btn-sm btn-primary"
                      disabled={busyId === inst.id}
                      onClick={() => handleAction(inst, 'deploy')}
                    >
                      <Play size={13} /> Déployer
                    </button>
                  )}
                </div>
                <button
                  className="btn btn-sm btn-danger"
                  disabled={busyId === inst.id}
                  onClick={() => handleDelete(inst)}
                >
                  <Trash2 size={13} />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {selected && (
        <div className="modal-backdrop" onClick={() => setSelected(null)}>
          <div className="drawer" onClick={(e) => e.stopPropagation()}>
            <div className="row" style={{ justifyContent: 'space-between' }}>
              <div>
                <h2 style={{ margin: 0 }}>{selected.name}</h2>
                <a href={selected.url} target="_blank" rel="noreferrer" className="muted">
                  {selected.url}
                </a>
              </div>
              <button className="btn btn-sm" onClick={() => setSelected(null)}>
                <X size={15} /> Fermer
              </button>
            </div>

            <div className="nav-tabs">
              {(['info', 'logs', 'terminal', 'compose'] as const).map((t) => (
                <button
                  key={t}
                  className={`nav-tab ${drawerTab === t ? 'active' : ''}`}
                  onClick={() => {
                    setDrawerTab(t);
                    if (t === 'logs') fetchLogs(selected.id);
                  }}
                >
                  {t === 'info' && 'Infos & Veille'}
                  {t === 'logs' && 'Logs Coolify'}
                  {t === 'terminal' && 'Drush & Commandes'}
                  {t === 'compose' && 'Compose & Script'}
                </button>
              ))}
            </div>

            {drawerTab === 'info' && (
              <div className="stack">
                {(progressMap[selected.id]?.status === 'deploying' ||
                  (selected.status === 'deploying' && !progressMap[selected.id]?.ready)) && (
                  <div className="card-elevated stack" style={{ gap: '0.5rem' }}>
                    <div className="row" style={{ justifyContent: 'space-between', fontSize: '0.84rem' }}>
                      <span className="row">
                        <Loader2 size={14} className="spin" />
                        <strong>
                          {progressMap[selected.id]?.stage || 'Déploiement & installation Drupal en cours…'}
                        </strong>
                      </span>
                      <span className="mono badge badge-accent">
                        {progressMap[selected.id]?.percent ?? 15}%
                      </span>
                    </div>
                    <div className="progress-track">
                      <div
                        className="progress-fill"
                        style={{ width: `${progressMap[selected.id]?.percent ?? 15}%` }}
                      />
                    </div>
                    {progressMap[selected.id]?.logs_tail && (
                      <pre className="code-box" style={{ maxHeight: 170 }}>
                        {progressMap[selected.id].logs_tail}
                      </pre>
                    )}
                  </div>
                )}

                <div className="card-elevated stack">
                  <div className="row" style={{ justifyContent: 'space-between' }}>
                    <span>Statut</span>
                    {statusBadge(progressMap[selected.id]?.status || selected.status)}
                  </div>
                  <div className="row" style={{ justifyContent: 'space-between' }}>
                    <span>Identifiants Admin Drupal</span>
                    <div className="row">
                      <code className="mono">
                        {selected.admin_user} / {selected.admin_password}
                      </code>
                      <button
                        className="btn btn-sm"
                        onClick={() => copy(`${selected.admin_user} / ${selected.admin_password}`)}
                      >
                        <Copy size={13} />
                      </button>
                    </div>
                  </div>
                  <div className="row" style={{ justifyContent: 'space-between' }}>
                    <span>UUID Coolify</span>
                    <code className="mono">{selected.coolify_service_uuid || 'Non déployé'}</code>
                  </div>
                  <div className="row">
                    <button
                      className="btn btn-sm"
                      onClick={() => handleAction(selected, 'restart')}
                    >
                      <RotateCcw size={13} /> Redémarrer
                    </button>
                    {selected.expires_at && (
                      <button className="btn btn-sm" onClick={() => saveNotes(48)}>
                        <Clock size={13} /> Prolonger +48h
                      </button>
                    )}
                  </div>
                </div>

                {selected.plan.warnings.length > 0 && (
                  <p className="muted">{selected.plan.warnings.join(' · ')}</p>
                )}

                <label className="field">
                  Journal de veille (notes sur ce test)
                  <textarea
                    rows={5}
                    placeholder="Ce que j'ai testé sur cette version / ce module..."
                    value={notesDraft}
                    onChange={(e) => setNotesDraft(e.target.value)}
                  />
                </label>
                <div className="row">
                  <button className="btn btn-primary btn-sm" onClick={() => saveNotes()}>
                    Enregistrer les notes
                  </button>
                </div>
              </div>
            )}

            {drawerTab === 'logs' && (
              <div className="stack">
                <div className="row" style={{ justifyContent: 'space-between' }}>
                  <span className="muted">Dernières 200 lignes du conteneur Drupal</span>
                  <button
                    className="btn btn-sm"
                    disabled={loadingLogs}
                    onClick={() => fetchLogs(selected.id)}
                  >
                    <RefreshCw size={13} className={loadingLogs ? 'spin' : ''} /> Rafraîchir
                  </button>
                </div>
                <pre className="code-box" style={{ maxHeight: '65vh' }}>
                  {logs || 'Chargement...'}
                </pre>
              </div>
            )}

            {drawerTab === 'terminal' && (
              <div className="stack">
                <div className="row">
                  {[
                    'vendor/bin/drush cr',
                    'vendor/bin/drush uli',
                    'vendor/bin/drush status',
                    'vendor/bin/drush updb -y',
                    "composer outdated 'drupal/*'",
                  ].map((q) => (
                    <button
                      key={q}
                      className="btn btn-sm mono"
                      disabled={runningCmd}
                      onClick={() => handleExec(q)}
                    >
                      {q.replace('vendor/bin/', '')}
                    </button>
                  ))}
                </div>
                <div className="row">
                  <input
                    type="text"
                    className="mono"
                    value={cmdInput}
                    onChange={(e) => setCmdInput(e.target.value)}
                    placeholder="Commande dans /var/www/drupal..."
                  />
                  <button
                    className="btn btn-primary btn-sm"
                    disabled={runningCmd}
                    onClick={() => handleExec()}
                  >
                    {runningCmd ? <Loader2 size={14} className="spin" /> : <Play size={14} />}
                    Exécuter
                  </button>
                </div>
                <div className="stack">
                  {commands.map((c) => (
                    <div key={c.id} className="card-elevated stack">
                      <div className="row" style={{ justifyContent: 'space-between' }}>
                        <code className="mono">{c.command}</code>
                        <div className="row">
                          <span className="badge">{c.status}</span>
                          {c.status === 'running' && (
                            <button className="btn btn-sm" onClick={() => pollRun(c)}>
                              <RefreshCw size={12} />
                            </button>
                          )}
                        </div>
                      </div>
                      {c.output && <pre className="code-box">{c.output}</pre>}
                    </div>
                  ))}
                </div>
              </div>
            )}

            {drawerTab === 'compose' && (
              <div className="stack">
                <strong>docker-compose.yml (Coolify)</strong>
                <pre className="code-box">{selected.compose}</pre>
                <strong>Script d’installation (lab-init.sh)</strong>
                <pre className="code-box">{selected.install_script}</pre>
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
};

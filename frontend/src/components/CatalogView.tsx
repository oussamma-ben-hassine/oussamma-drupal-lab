import React, { useState } from 'react';
import {
  ExternalLink,
  Loader2,
  Play,
  Plus,
  RefreshCw,
  ShieldAlert,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { api } from '../api';
import type { CatalogResponse, Distribution, User } from '../types';

interface Props {
  user: User;
  catalog: CatalogResponse | null;
  onReload: () => Promise<void>;
  onLaunchFromCatalog: (prefill: {
    flavor?: string;
    distribution_slug?: string;
    core_major?: string;
    prompt?: string;
  }) => void;
  flash: (type: 'ok' | 'err', msg: string) => void;
}

export const CatalogView: React.FC<Props> = ({
  user,
  catalog,
  onReload,
  onLaunchFromCatalog,
  flash,
}) => {
  const [refreshing, setRefreshing] = useState(false);
  const [showAddDist, setShowAddDist] = useState(false);
  const [distForm, setDistForm] = useState({
    name: '',
    package: '',
    constraint: '',
    php_min: '8.3',
    default_profile: 'standard',
    description: '',
    install_notes: '',
  });

  const handleRefresh = async (aiEnrich: boolean) => {
    setRefreshing(true);
    try {
      await api.refreshCatalog(aiEnrich);
      await onReload();
      flash('ok', aiEnrich ? 'Catalogue mis à jour via drupal.org, Packagist & IA.' : 'Catalogue actualisé.');
    } catch (e) {
      flash('err', e instanceof Error ? e.message : 'Erreur mise à jour catalogue');
    } finally {
      setRefreshing(false);
    }
  };

  const handleAddDist = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      await api.createDistribution(distForm);
      setShowAddDist(false);
      setDistForm({
        name: '',
        package: '',
        constraint: '',
        php_min: '8.3',
        default_profile: 'standard',
        description: '',
        install_notes: '',
      });
      await onReload();
      flash('ok', 'Distribution ajoutée.');
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Erreur ajout');
    }
  };

  const toggleDist = async (d: Distribution) => {
    try {
      await api.updateDistribution(d.id, { ...d, enabled: !d.enabled });
      await onReload();
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Erreur mise à jour');
    }
  };

  const removeDist = async (d: Distribution) => {
    if (!window.confirm(`Supprimer la distribution « ${d.name} » ?`)) return;
    try {
      await api.deleteDistribution(d.id);
      await onReload();
      flash('ok', 'Distribution supprimée.');
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Erreur suppression');
    }
  };

  return (
    <div className="stack">
      <div className="section-head">
        <div>
          <h1>Catalogue Versions & Distributions</h1>
          <p className="muted">
            Synchronisé avec drupal.org, Packagist et Docker Hub, puis enrichi par votre IA oussamma.tn.
          </p>
        </div>
        {user.is_superadmin && (
          <div className="row">
            <button
              className="btn btn-primary"
              disabled={refreshing}
              onClick={() => handleRefresh(true)}
            >
              {refreshing ? <Loader2 size={15} className="spin" /> : <Sparkles size={15} />}
              Mettre à jour (Sources + IA)
            </button>
            <button
              className="btn"
              disabled={refreshing}
              onClick={() => handleRefresh(false)}
              title="Sources uniquement sans appel LLM"
            >
              <RefreshCw size={15} />
            </button>
          </div>
        )}
      </div>

      {catalog?.ai_overview && (
        <div className="card stack">
          <div className="row" style={{ justifyContent: 'space-between' }}>
            <span className="badge badge-accent">
              <Sparkles size={13} /> Synthèse de veille IA
            </span>
            {catalog.updated_at && (
              <span className="muted">
                Mis à jour : {new Date(catalog.updated_at).toLocaleString('fr-FR')}
              </span>
            )}
          </div>
          <p style={{ margin: 0 }}>{catalog.ai_overview}</p>
          {catalog.last_report.length > 0 && (
            <details>
              <summary className="muted" style={{ cursor: 'pointer' }}>
                Journal de synchronisation ({catalog.last_report.length} entrées)
              </summary>
              <ul className="muted" style={{ marginTop: '0.5rem' }}>
                {catalog.last_report.map((r, i) => (
                  <li key={i}>{r}</li>
                ))}
              </ul>
            </details>
          )}
        </div>
      )}

      <div className="stack">
        <h2 style={{ margin: 0, fontSize: '1.1rem' }}>Branches Drupal Core</h2>
        <div className="grid-3">
          {(catalog?.branches || []).map((b) => (
            <div key={b.major} className="card stack">
              <div className="row" style={{ justifyContent: 'space-between' }}>
                <strong style={{ fontSize: '1.05rem' }}>Drupal {b.major}</strong>
                <span className="badge badge-ok mono">{b.latest}</span>
              </div>
              <div className="row">
                <span className="badge">PHP min {b.php_min}</span>
                <span className="badge badge-accent">Recommandé {b.php_recommended}</span>
              </div>
              {b.notes && <p className="muted" style={{ margin: 0 }}>{b.notes}</p>}
              <button
                className="btn btn-sm btn-primary"
                onClick={() =>
                  onLaunchFromCatalog({
                    flavor: 'core',
                    core_major: b.major,
                  })
                }
              >
                <Play size={13} /> Tester Drupal {b.major}
              </button>
            </div>
          ))}
        </div>
      </div>

      <div className="stack">
        <div className="row" style={{ justifyContent: 'space-between' }}>
          <h2 style={{ margin: 0, fontSize: '1.1rem' }}>Distributions & Profils</h2>
          {user.is_superadmin && (
            <button className="btn btn-sm" onClick={() => setShowAddDist((v) => !v)}>
              <Plus size={14} /> Ajouter une distribution
            </button>
          )}
        </div>

        {showAddDist && user.is_superadmin && (
          <form className="card stack" onSubmit={handleAddDist}>
            <div className="grid-3">
              <label className="field">
                Nom
                <input
                  type="text"
                  required
                  value={distForm.name}
                  onChange={(e) => setDistForm({ ...distForm, name: e.target.value })}
                />
              </label>
              <label className="field">
                Paquet Composer
                <input
                  type="text"
                  required
                  placeholder="vendor/project"
                  value={distForm.package}
                  onChange={(e) => setDistForm({ ...distForm, package: e.target.value })}
                />
              </label>
              <label className="field">
                Profil Drush
                <input
                  type="text"
                  value={distForm.default_profile}
                  onChange={(e) => setDistForm({ ...distForm, default_profile: e.target.value })}
                />
              </label>
            </div>
            <label className="field">
              Description
              <input
                type="text"
                value={distForm.description}
                onChange={(e) => setDistForm({ ...distForm, description: e.target.value })}
              />
            </label>
            <label className="field">
              Notes d’installation (Composer / PHP / mémoire)
              <textarea
                rows={2}
                value={distForm.install_notes}
                onChange={(e) => setDistForm({ ...distForm, install_notes: e.target.value })}
              />
            </label>
            <div className="row">
              <button type="submit" className="btn btn-primary btn-sm">
                Enregistrer
              </button>
            </div>
          </form>
        )}

        <div className="grid-2">
          {(catalog?.distributions || []).map((d) => (
            <div key={d.id} className="card stack" style={{ opacity: d.enabled ? 1 : 0.55 }}>
              <div className="row" style={{ justifyContent: 'space-between' }}>
                <div>
                  <strong>{d.name}</strong>
                  <div className="muted mono" style={{ fontSize: '0.78rem' }}>
                    {d.package} {d.latest_version ? `· ${d.latest_version}` : ''}
                  </div>
                </div>
                <span className="badge">{d.source === 'ai' ? 'Suggérée IA' : d.source}</span>
              </div>
              {d.description && <p style={{ margin: 0, fontSize: '0.88rem' }}>{d.description}</p>}
              {d.install_notes && (
                <p className="muted" style={{ margin: 0, fontSize: '0.8rem' }}>
                  {d.install_notes}
                </p>
              )}
              <div className="row" style={{ justifyContent: 'space-between' }}>
                <button
                  className="btn btn-sm btn-primary"
                  onClick={() =>
                    onLaunchFromCatalog({
                      flavor: 'distribution',
                      distribution_slug: d.slug,
                    })
                  }
                >
                  <Play size={13} /> Déployer
                </button>
                {user.is_superadmin && (
                  <div className="row">
                    <button className="btn btn-sm" onClick={() => toggleDist(d)}>
                      {d.enabled ? 'Désactiver' : 'Activer'}
                    </button>
                    <button className="btn btn-sm btn-danger" onClick={() => removeDist(d)}>
                      <Trash2 size={13} />
                    </button>
                  </div>
                )}
              </div>
            </div>
          ))}
        </div>
      </div>

      {(catalog?.releases || []).length > 0 && (
        <div className="stack">
          <h2 style={{ margin: 0, fontSize: '1.1rem' }}>Dernières releases drupal.org</h2>
          <div className="card stack">
            {(catalog?.releases || []).map((r) => (
              <div
                key={r.version}
                className="row"
                style={{
                  justifyContent: 'space-between',
                  paddingBottom: '0.6rem',
                  borderBottom: '1px solid var(--border-subtle)',
                }}
              >
                <div className="stack" style={{ gap: '0.2rem', flex: 1 }}>
                  <div className="row">
                    <strong className="mono">{r.version}</strong>
                    <span className="muted">{r.date}</span>
                    {r.security && (
                      <span className="badge badge-err">
                        <ShieldAlert size={12} /> Sécurité
                      </span>
                    )}
                    {r.release_url && (
                      <a href={r.release_url} target="_blank" rel="noreferrer" className="muted">
                        <ExternalLink size={12} />
                      </a>
                    )}
                  </div>
                  {r.ai_summary && <span className="muted">{r.ai_summary}</span>}
                </div>
                <button
                  className="btn btn-sm"
                  onClick={() =>
                    onLaunchFromCatalog({
                      flavor: 'core',
                      core_major: r.version.split('.')[0],
                      prompt: `Installer Drupal ${r.version} pour tester cette release`,
                    })
                  }
                >
                  <Play size={12} /> Tester
                </button>
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
};

import React, { useEffect, useState } from 'react';
import { Copy, Loader2, Play, Send, Sparkles, Terminal, Trash2 } from 'lucide-react';
import { api } from '../api';
import type {
  AiStatus,
  AssistantMessage,
  CheatsheetCategory,
  Instance,
  SuggestedCommand,
} from '../types';

interface Props {
  aiStatus: AiStatus | null;
  instances: Instance[];
  flash: (type: 'ok' | 'err', msg: string) => void;
}

export const AssistantView: React.FC<Props> = ({ aiStatus, instances, flash }) => {
  const [history, setHistory] = useState<AssistantMessage[]>([]);
  const [cheatsheet, setCheatsheet] = useState<CheatsheetCategory[]>([]);
  const [instanceId, setInstanceId] = useState<number | ''>('');
  const [input, setInput] = useState('');
  const [sending, setSending] = useState(false);
  const [lastCommands, setLastCommands] = useState<SuggestedCommand[]>([]);
  const [cmdResult, setCmdResult] = useState<string>('');

  useEffect(() => {
    api.getAssistantHistory().then(setHistory).catch(() => {});
    api.getCheatsheet().then((r) => setCheatsheet(r.categories)).catch(() => {});
  }, []);

  const handleSend = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!input.trim() || sending) return;
    const text = input.trim();
    setInput('');
    setSending(true);
    try {
      const res = await api.chatAssistant(text, instanceId ? Number(instanceId) : null);
      setHistory((prev) => [
        ...prev,
        { id: Date.now(), role: 'user', content: text, instance_id: instanceId || null, created_at: new Date().toISOString() },
        { id: Date.now() + 1, role: 'assistant', content: res.reply, instance_id: instanceId || null, created_at: new Date().toISOString() },
      ]);
      setLastCommands(res.suggested_commands || []);
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Erreur assistant IA');
    } finally {
      setSending(false);
    }
  };

  const handleRunOnInstance = async (command: string) => {
    if (!instanceId) {
      navigator.clipboard.writeText(command);
      flash('ok', 'Commande copiée (sélectionnez une instance pour exécuter directement).');
      return;
    }
    try {
      const run = await api.execCommand(Number(instanceId), command);
      setCmdResult(`$ ${command}\n[${run.status}]\n${run.output || '(Exécution lancée sur Coolify)'}`);
      flash('ok', 'Commande envoyée au conteneur.');
    } catch (err) {
      flash('err', err instanceof Error ? err.message : 'Erreur exécution');
    }
  };

  const clearHistory = async () => {
    await api.clearAssistantHistory();
    setHistory([]);
    setLastCommands([]);
  };

  return (
    <div className="stack">
      <div className="section-head">
        <div>
          <h1>Assistant IA & Commandes Système</h1>
          <p className="muted">
            Aide sur Drush, Composer, Docker, permissions Linux et dépannage — connecté à votre IA oussamma.tn.
          </p>
        </div>
        <div className="row">
          <select
            style={{ width: 'auto', minWidth: 230 }}
            value={instanceId}
            onChange={(e) => setInstanceId(e.target.value ? Number(e.target.value) : '')}
          >
            <option value="">Aucune instance attachée</option>
            {instances.map((i) => (
              <option key={i.id} value={i.id}>
                {i.name} ({i.status})
              </option>
            ))}
          </select>
          <button className="btn btn-sm" onClick={clearHistory}>
            <Trash2 size={14} /> Vider
          </button>
        </div>
      </div>

      <div className="grid-2" style={{ alignItems: 'start' }}>
        <div className="card stack">
          <div className="row" style={{ justifyContent: 'space-between' }}>
            <span className="badge badge-accent">
              <Sparkles size={13} /> Chat Technique
            </span>
            {aiStatus && (
              <span className="muted">
                {aiStatus.available ? `${aiStatus.provider} · ${aiStatus.model}` : 'IA désactivée'}
              </span>
            )}
          </div>

          <div className="stack" style={{ maxHeight: 440, overflowY: 'auto' }}>
            {history.length === 0 ? (
              <p className="muted">
                Posez une question : « Comment débloquer la mémoire Composer ? », « Comment appliquer une Drupal Recipe ? », « Pourquoi j’ai une erreur 500 sur settings.php ? »
              </p>
            ) : (
              history.map((m) => (
                <div
                  key={m.id}
                  className="card-elevated"
                  style={{
                    borderColor: m.role === 'user' ? 'var(--border-strong)' : 'var(--accent-soft)',
                  }}
                >
                  <div className="muted" style={{ fontSize: '0.72rem', marginBottom: '0.25rem' }}>
                    {m.role === 'user' ? 'Vous' : 'Assistant Drupal Lab'}
                  </div>
                  <div style={{ whiteSpace: 'pre-wrap', fontSize: '0.88rem' }}>{m.content}</div>
                </div>
              ))
            )}
          </div>

          {lastCommands.length > 0 && (
            <div className="stack">
              <strong style={{ fontSize: '0.84rem' }}>Commandes suggérées</strong>
              {lastCommands.map((c, idx) => (
                <div key={idx} className="card-elevated stack" style={{ gap: '0.35rem' }}>
                  <div className="row" style={{ justifyContent: 'space-between' }}>
                    <strong style={{ fontSize: '0.84rem' }}>{c.label}</strong>
                    <div className="row">
                      <button
                        className="btn btn-sm"
                        onClick={() => {
                          navigator.clipboard.writeText(c.command);
                          flash('ok', 'Copié.');
                        }}
                      >
                        <Copy size={12} />
                      </button>
                      {instanceId && (
                        <button
                          className="btn btn-sm btn-primary"
                          onClick={() => handleRunOnInstance(c.command)}
                        >
                          <Play size={12} /> Exécuter
                        </button>
                      )}
                    </div>
                  </div>
                  <code className="mono" style={{ fontSize: '0.78rem' }}>
                    {c.command}
                  </code>
                  {c.description && <span className="muted">{c.description}</span>}
                </div>
              ))}
            </div>
          )}

          <form className="row" onSubmit={handleSend}>
            <input
              type="text"
              placeholder="Votre question système / Drush / Docker..."
              value={input}
              onChange={(e) => setInput(e.target.value)}
            />
            <button type="submit" className="btn btn-primary" disabled={sending}>
              {sending ? <Loader2 size={15} className="spin" /> : <Send size={15} />}
            </button>
          </form>

          {cmdResult && <pre className="code-box">{cmdResult}</pre>}
        </div>

        <div className="stack">
          {cheatsheet.map((cat) => (
            <div key={cat.title} className="card stack">
              <div className="row">
                <Terminal size={16} />
                <strong>{cat.title}</strong>
              </div>
              {cat.items.map((it) => (
                <div
                  key={it.command}
                  className="card-elevated stack"
                  style={{ gap: '0.25rem', padding: '0.7rem' }}
                >
                  <div className="row" style={{ justifyContent: 'space-between' }}>
                    <strong style={{ fontSize: '0.84rem' }}>{it.label}</strong>
                    <div className="row">
                      <button
                        className="btn btn-sm"
                        onClick={() => {
                          navigator.clipboard.writeText(it.command);
                          flash('ok', 'Commande copiée.');
                        }}
                      >
                        <Copy size={12} />
                      </button>
                      {instanceId && (
                        <button
                          className="btn btn-sm btn-primary"
                          onClick={() => handleRunOnInstance(it.command)}
                        >
                          <Play size={12} />
                        </button>
                      )}
                    </div>
                  </div>
                  <code className="mono" style={{ fontSize: '0.76rem' }}>
                    {it.command}
                  </code>
                  <span className="muted" style={{ fontSize: '0.76rem' }}>
                    {it.description}
                  </span>
                </div>
              ))}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
};

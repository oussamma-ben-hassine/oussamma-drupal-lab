# Drupal Lab (`lab.oussamma.tn`)

Plateforme standalone de sandboxes Drupal Docker à la demande sur **Coolify**, intégrée à l'écosystème **`oussamma.tn`**.

## Architecture & Sécurité

- **Backend (`backend/`)** : Rust (`Axum 0.8` + `SQLite WAL`), chiffrement **AES-256-GCM** de la clé API Coolify au repos.
- **Frontend (`frontend/`)** : React + TypeScript + Vite, thème synchronisé automatiquement avec `oussamma.tn` (`/api/bootstrap`).
- **SSO `oussamma.tn` (OIDC + PKCE `S256`)** :
  - **Tous les comptes** `oussamma.tn` peuvent se connecter, lancer et gérer leurs sandboxes Drupal.
  - **L'onglet Configuration** (clé API Coolify, serveur/projet cible, clients OIDC, quotas, catalogue de distributions) est strictement réservé au rôle **`super-admin`**.
- **Veille & Résolution IA** (via la config LLM du Backoffice `oussamma.tn`) :
  - Mise à jour automatique et manuelle des versions Core (`drupal.org` + `Packagist` + `Docker Hub`) et des distributions (`Drupal CMS`, `Varbase`, `Open Social`, `Thunder`, `LocalGov` + suggestions IA).
  - Résolution IA du plan d'installation (paquet Composer, PHP, base de données, profil, modules, recipes, commandes Drush) + génération `docker-compose.yml`.
  - Assistant IA technique & aide-mémoire commandes système / Drush / Composer, avec exécution directe dans les conteneurs via Coolify.

## Déploiement sur Coolify (`lab.oussamma.tn`)

1. Ajoutez un enregistrement DNS wildcard `*.lab.oussamma.tn` pointant vers votre VPS (en plus de `lab.oussamma.tn`).
2. Dans `oussamma.tn` Backoffice → **Serveur OpenID (SSO)** :
   - Créez un client OIDC pour la connexion (`https://lab.oussamma.tn/callback`) ouvert aux rôles souhaités.
   - Si ce client n'est pas restreint uniquement à `super-admin`, créez un second client strictement `super-admin` pour la synchronisation de la config IA (`/api/admin/ecosystem-sync`) et renseignez-le dans **Configuration → SSO & Config IA**.
3. Dans Coolify, créez une ressource **Docker Compose** pointant sur ce dépôt (port exposé `8096`, domaine `https://lab.oussamma.tn`).
4. Connectez-vous sur `https://lab.oussamma.tn` avec votre compte Super-Admin, ouvrez **Configuration**, collez votre **clé API Coolify**, testez la connexion et sélectionnez votre serveur & projet cibles.

# Règles métier

Liste courte des règles que le code applique. À mettre à jour dans le même changement que le code.

## Liens devslot

- Un lien est toujours confirmé dans la fenêtre, avec l'hôte et l'instance (ou son hash) nommés, avant toute connexion SSH.
- Deux formes : `tunneler://devslot/<hôte>/<instance>` (nom complet) et `tunneler://ds/<hôte>/<code>` (fin hexadécimale du nom, 4 à 16 caractères `0-9a-f`, après le dernier `-`).
- Un lien court n'ouvre une instance que si exactement une instance de l'hôte a un nom finissant par `-<code>`. Aucune : erreur d'introuvable. Plusieurs : erreur d'ambiguïté qui les nomme. Tunneler ne choisit jamais.
- Le schéma et l'autorité sont insensibles à la casse. Les segments sont décodés une seule fois. Une requête, un fragment, un utilisateur, un port ou un autre nombre de segments rend le lien invalide.

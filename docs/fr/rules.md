# Règles métier

Liste courte des règles que le code applique. À mettre à jour dans le même changement que le code.

## Liens devslot

- Un lien est confirmé dans la fenêtre, avec l'hôte et l'instance (ou son hash) nommés, avant toute connexion SSH, sauf si son hôte est de confiance. La confiance est un choix, par hôte : la case « Ouvrir les liens vers `hôte` sans demander » n'est jamais cochée par défaut et suit le délai d'activation d'une seconde.
- Le daemon décide : `devslot.open_link` vérifie que l'hôte est dans le `ssh_config`, la confiance, la limite et l'adresse d'écoute. Les hôtes de confiance sont stockés à part des réglages (clé `devslot_trusted_hosts`) et ne changent que par confiance et retrait, donc enregistrer les réglages ne peut jamais ramener un hôte révoqué.
- Un hôte de confiance ouvre au plus 3 liens par 60 secondes (les tentatives échouées comptent). Au-delà, et quand l'adresse d'écoute par défaut n'est pas la boucle locale, la fenêtre de confirmation s'affiche avec la raison et sans la case.
- Un lien ouvert sans demander ne supprime jamais un tunnel enregistré périmé (il reste dans la liste à revoir).
- « Arrêter et retirer » ne supprime que les tunnels créés par ce lien, enregistrés ou non, prêts ou non ; ceux qui existaient déjà restent.
- Un hôte de confiance qui n'est plus dans le `ssh_config` reçoit l'explication « hôte inconnu », sans connexion.
- Deux formes : `tunneler://devslot/<hôte>/<instance>` (nom complet) et `tunneler://ds/<hôte>/<code>` (fin hexadécimale du nom, 4 à 16 caractères `0-9a-f`, après le dernier `-`).
- Un lien court n'ouvre une instance que si exactement une instance de l'hôte a un nom finissant par `-<code>`. Aucune : erreur d'introuvable. Plusieurs : erreur d'ambiguïté qui les nomme. Tunneler ne choisit jamais.
- Le schéma et l'autorité sont insensibles à la casse. Les segments sont décodés une seule fois. Une requête, un fragment, un utilisateur, un port ou un autre nombre de segments rend le lien invalide.

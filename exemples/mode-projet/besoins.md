# Courses — besoins

## Le problème

À la maison, la liste de courses vit sur un bout de papier ou dans trois applications de notes.
On oublie des articles, on en achète deux fois. On veut **une seule liste partagée**, simple,
utilisable au magasin d'une main.

## Pour qui

- Un foyer de deux à cinq personnes, chacune sur son téléphone ou son ordinateur.
- Pas de compte à créer pour commencer : une liste se partage par un lien.

## Ce que doit faire l'outil

1. **Ma liste** (voir `maquette/liste.html`) : ajouter un article (nom, quantité facultative),
   le cocher quand il est dans le chariot, le décocher, le supprimer. Les articles non cochés
   restent en haut, les cochés descendent, barrés.
2. **Rayons** : chaque article peut avoir un rayon (fruits et légumes, frais, épicerie,
   hygiène, autre) ; la liste se groupe par rayon.
3. **Partage** : un lien secret donne accès à la liste ; les changements des autres apparaissent
   en moins de cinq secondes, sans recharger.
4. **Vider les cochés** : un bouton retire tous les articles cochés, après confirmation.
5. **Habitudes** : en tapant un nom, l'outil propose les articles déjà achetés.

## Hors périmètre

- Prix, budget, recettes, plusieurs listes par foyer, notifications.
- Application mobile native : une page web qui s'installe sur l'écran d'accueil suffit.

## Contraintes techniques

- Application web : TypeScript, un serveur Node (Fastify) et SQLite, une page sans framework
  lourd (Vite, HTML et TypeScript).
- Tests : unitaires (Vitest) et un test de bout en bout du parcours « ajouter, cocher, vider »
  (Playwright). La CI (GitHub Actions) lance les deux.
- Accessible au clavier, lisible sur un téléphone de 360 px de large.

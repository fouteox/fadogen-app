# Sync d'équipe P2P via iroh, sans serveur central

La sync iCloud de l'app Swift est abandonnée et aucun backend n'est introduit à la place : l'état d'équipe circule de pair à pair. Le blob chiffré est annoncé sur iroh-gossip (un topic par équipe) puis transféré de pair à pair selon l'ADR 0024, la confidentialité et l'authenticité viennent de l'enveloppe elle-même (age multi-destinataires + signature Ed25519, ADR 0008), donc aucun relais n'a à être de confiance. L'invitation passe par une connexion QUIC iroh authentifiée, vérifiée par un SAS à 6 chiffres. Contrepartie structurelle assumée : pas de délivrance garantie (un pair hors ligne pendant un retrait garde une copie locale périmée jusqu'à reconnexion) ; un store-and-forward éventuel est un choix futur, pas un prérequis.

## Vérification d'une invitation

Six chiffres ne valent que si personne ne choisit une entrée du code en connaissant les autres (RFC 6189, section 4.4.1.1). Lier le code au canal par l'exporteur TLS de la RFC 5705 distingue deux canaux mais n'engage aucun des deux côtés, la poignée de main se terminant avant que l'invité n'envoie ses clés. L'échange comporte donc un engagement : l'invité envoie le condensé de ses clés, de son nom et d'un aléa, l'admin répond par son propre aléa, puis l'invité révèle ce qu'il avait engagé. Le code couvre l'exporteur, les deux aléas, l'identité révélée et l'invitation.

Une invitation ne sert qu'à un engagement et s'éteint à l'heure fixée à son émission : la première demande la consomme avant que l'aléa de l'admin ne parte, sans quoi un appareil abandonnerait et recommencerait jusqu'à un code qui l'arrange. Un appareil légitime qui perd la connexion en cours de route demande donc une nouvelle invitation, et l'app de l'admin le lui dit.

Le code saisi par l'admin authentifie l'invité auprès de lui, pas l'inverse : qui remplace l'invitation par la sienne répond sans attendre aucun code. L'app de l'invité garde donc l'équipe reçue en mémoire et ne la rejoint qu'une fois que l'invité a confirmé que l'admin, joint de vive voix, a accepté son code. C'est sur cette confirmation que repose l'épinglage du genesis au premier contact.

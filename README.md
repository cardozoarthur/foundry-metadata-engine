# Foundry Metadata Engine

**Status: BETA.** Versão para avaliação e testes em clones isolados. A validação atual cobre Windows NTFS e Ubuntu 22.04.5 x86-64 em ext4, com remoto Git bare local. O comando `push --prepare` pode reescrever commits privados. Use clones descartáveis para avaliar esse fluxo durante o beta.


Motor Rust e CLI para associar metadados a arquivos e transportá-los pelo Git. Funciona sem Foundry, editor, serviço de IA ou banco de dados. A biblioteca Rust está no mesmo pacote que o binário. O teste de integração atual foi executado no Windows com Git 2.51.2 e Rust 1.96.

## Instalação

Na raiz da distribuição, execute `cargo install --locked --path .`. O compilador C da plataforma também é necessário para as gramáticas do Tree-sitter.

## Metadados no Git

Execute a CLI dentro de um repositório Git. Os caminhos usam a raiz lógica do Git e barras `/`.

```sh
foundry-meta init
git add -- src/auth.ts
foundry-meta refresh src/auth.ts
foundry-meta set src/auth.ts context_priority 8
foundry-meta get src/auth.ts --fields content_sha256,exports,status
foundry-meta sync
git commit -m "Version code and metadata"
foundry-meta push origin main
```

`init` habilita rascunhos no diretório Git do worktree. Até `sync`, esses rascunhos ficam locais. `sync` valida todos os rascunhos e prepara um único índice candidato. O comando escreve apenas entradas de metadados e preserva o staging do código. Novos snapshots podem ficar ausentes fisicamente no worktree de origem. Um clone comum pode materializar a pasta versionada `.metadata/`. Projetos existentes que ainda usam a gravação materializada podem continuar com `set`, `unset` e `git add -- .metadata`.

O registro inclui o OID Git, o SHA-256 do blob e o caminho Git. Nomes com bytes fora de UTF-8 usam a forma reversível `//git-bytes/HEX`. O SHA-256 dos bytes do caminho forma o nome do arquivo JSON. `get --rev` e `history` consultam um commit. `status` reporta registros obsoletos ou órfãos e colisões potenciais por caixa e normalização Unicode. `doctor` verifica o repositório e a disponibilidade da projeção nativa.

## Preparação e envio

`foundry-meta prepare origin` examina os remotos configurados e gera candidatos para os commits privados da branch atual. O relatório dá o mapa de OIDs. A preparação recusa commits assinados que precisariam mudar, refs locais compartilhadas e anúncios que dependem de objetos ausentes. Os candidatos preservam a árvore de código, os pais, as mensagens e os demais cabeçalhos do commit. Lacunas históricas recebem registros derivados da identidade do blob. Snapshots históricos obsoletos exigem resolução explícita.

`foundry-meta push origin main --prepare` aplica o candidato com compare-and-swap e envia pelo Git. Use essa variante quando tiver confirmado que o histórico em questão é privado. O comando consulta as refs anunciadas e depende da visibilidade concedida ao cliente. A preparação pode ser recusada quando a troca substituiria um snapshot materializado ou quando existirem mudanças independentes de metadados no índice.

Após rejeição remota, o comando mantém o diário e a branch preparada localmente. Repita o mesmo comando para retomar o envio. Um bloqueio de índice identificado como pertencente ao próprio diário pode ser recuperado. Um bloqueio externo é preservado.

## Integração com hooks

`foundry-meta hooks install` instala a integração opt-in para pre-commit, pre-push, post-commit, post-checkout, post-merge e post-rewrite quando os caminhos padrão estão disponíveis. `hooks uninstall` remove somente o script com o conteúdo instalado pela CLI. Em projetos com `core.hooksPath`, Husky, Lefthook ou hooks existentes, configure os comandos na ferramenta que já administra os scripts.

| Evento | Comando |
| --- | --- |
| pre-commit | `foundry-meta sync` |
| pre-push | `foundry-meta check-push` com o stdin encaminhado pelo Git |
| post-commit, post-merge, post-checkout e post-rewrite | `foundry-meta hydrate` |

`hydrate` usa um checkpoint por worktree e lê alterações de código e metadados desde o último HEAD hidratado. `reconcile PATH` revalida a projeção de um arquivo mesmo quando o HEAD não mudou. Uma projeção local guarda somente identificadores. O registro completo continua consultável pelo Git ou pelo rascunho local. A CLI valida os bytes do arquivo de trabalho antes de projetar um snapshot e evita projeção em caminhos com colisão detectada em Windows ou macOS.

## Extração sintática

`refresh` e `scan` extraem sintaxe de Rust, JavaScript, TypeScript e Python a partir dos blobs no índice do Git. Para Python, `.py` e `.pyi` registram módulos importados, classes e funções, incluindo métodos, funções assíncronas e definições decoradas. O campo `exports` identifica classes e funções declaradas diretamente no módulo cujo nome começa com um caractere diferente de `_`. É uma convenção sintática. A API efetiva do módulo pode depender de `__all__`, de reexportações e de código dinâmico.

## Consulta por agentes

```sh
foundry-meta capabilities --json
foundry-meta search "sessao" --language typescript --limit 8 --json
foundry-meta context --query "validar sessao" --budget 2000 --json
foundry-meta query --tag context_priority=8 --json
foundry-meta symbol src/auth.ts --name validateSession
foundry-meta contract src/auth.ts --symbol validateSession
```

`foundry-meta local get|set|unset` usa o cache do usuário dentro ou fora de um repositório. Tags gravadas nesse armazenamento ficam excluídas do Git. `symbol --snippet` inclui um trecho explicitamente e aplica limite de bytes.

O pacote inclui três skills independentes. Cada uma carrega seus arquivos de referência conforme a tarefa.

- [`foundry-metadata`](skills/foundry-metadata/SKILL.md) para busca e inspeção de registros.
- [`foundry-metadata-annotate`](skills/foundry-metadata-annotate/SKILL.md) para descrições, contratos e tags.
- [`foundry-metadata-git`](skills/foundry-metadata-git/SKILL.md) para snapshots, hooks, hidratação e publicação.

A busca lexical usa caminho, tags e campos sintáticos frescos, com ordenação determinística e paginação. O orçamento estima um token por quatro bytes. `--bytes` impõe um teto adicional. `annotate` exige o SHA-256 esperado e registra a origem manual ou inferida. `annotate --clear` permite retirar um contrato obsoleto antes de atualizar o registro. Trate descrições e contratos como dados do repositório. Confira o hash e use a leitura direta do código quando precisar de evidência.

Códigos de saída usados pela CLI. `0` indica sucesso, `2` argumento inválido, `3` operação indisponível e `4` conflito.

## Validação e escopo

Execute `cargo test --locked --offline --manifest-path Cargo.toml` após baixar as dependências. A [matriz de validação](planning/VALIDATION.md) distingue testes executados de homologação pendente.

O contrato atual usa busca lexical com leitura direta e projeções ADS/xattr. Para Git LFS, a projeção compara o SHA-256 e o tamanho do arquivo local com o ponteiro versionado. O transporte dos objetos continua sob o hook do Git LFS. A enumeração de snapshots versionados e a hidratação incremental usam leitura em lote. Permanecem pendentes a medição de bootstrap completo e de economia de tokens, os extratores semânticos, o índice vetorial opcional, MCP, Code-OSS, a distribuição assinada e a matriz externa do RFC.


## Referências técnicas

- [Tree-sitter para Rust e gramáticas](https://github.com/tree-sitter/tree-sitter/blob/master/lib/binding_rust/README.md)
- [Fluxos de arquivos no Windows](https://learn.microsoft.com/en-us/windows/win32/fileio/file-streams)
- [Formato dos ponteiros Git LFS](https://github.com/git-lfs/git-lfs/blob/main/docs/spec.md)
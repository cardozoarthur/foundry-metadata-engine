# Validação do Metadata Engine

| ID | Propriedade | Método | Estado | Resultado |
| --- | --- | --- | --- | --- |
| V01 | Round trip de código e registros | Git bare e clone em Windows NTFS | Aprovada | Dois caminhos com blob igual conservaram tags distintas. Uma edição fora do índice ficou fora do commit. |
| V02 | Integridade do índice | Alterar blob após criar rascunho e simular trava de outro Git | Aprovada | O lote obsoleto foi rejeitado. A trava externa e o staging de código foram preservados. |
| V03 | Convivência de hooks | Instalação, remoção e commit com o binário no PATH do Git | Aprovada | O hook próprio executou. Um hook anterior e a configuração core.hooksPath foram preservados. |
| V04 | Projeção e recepção | Exercitar ADS ou fallback e hidratação entre dois commits | Aprovada | Preservação dos bytes e leitura de apenas um registro no cenário em que só uma tag mudou. |
| V05 | Busca e proveniência | Fixtures TypeScript e Rust, limite JSON, mudança de blob | Aprovada | Símbolos obsoletos saíram da busca. A escrita com hash incorreto foi rejeitada. |
| V06 | Publicação privada | Preparar dois commits, criar ref local compartilhada e forçar rejeição do bare | Aprovada | A ref compartilhada bloqueou a preparação. A rejeição reteve o diário. O retry reaproveitou os OIDs e o índice preservou o blob staged. |
| V07 | Outros casos Git | Clones rasos, worktrees e execução de um servidor LFS | Planejada | Casos ainda fora da cobertura observada. |
| V08 | Homologação e escala | Outras distribuições Linux, macOS, exFAT, provedores e Git por SSH/HTTPS | Bloqueada | A validação cobre Windows NTFS e Ubuntu 22.04.5 x86-64 em ext4, ambos com remoto Git bare local. |
| V09 | Portabilidade sem projeção | Caminho não UTF-8 injetado no índice com bytes originais | Aprovada | O commit recuperou o registro e a projeção foi pulada. |
| V10 | Tags privadas fora do Git | Processo CLI com cache temporário por usuário | Aprovada | As tags ficaram no cache sem gravar no código nem criar .metadata. |
| V11 | Topologia e assinatura | Merge de dois pais e cabeçalho sintético de assinatura | Aprovada | Os pais, mensagem, autor e datas foram preservados. A reconstrução assinada foi recusada. |
| V12 | Hidratação incremental em escala | 10.000 snapshots sintéticos, 5 alterados, checkpoint pré-preenchido | Aprovada | 5 projeções em 1.141,84 ms no binário otimizado em Windows NTFS. Snapshot-base JSON bruto de 4.070.000 bytes e 2.035 bytes alterados. |
| V13 | Ponteiro Git LFS | Ponteiro canônico no blob com arquivo materializado e alteração divergente | Aprovada | O arquivo correspondente aceitou projeção ou fallback. A versão divergente foi pulada. |
| V14 | Extração de Python | Blobs staged em .py e .pyi, decorador, imports e controle negativo de sintaxe | Aprovada | O parser retornou símbolos, trecho e imports da versão staged. A sintaxe inválida foi recusada e o snapshot anterior permaneceu obsoleto. |
| V15 | Beta Linux em Pelotas | Ubuntu 22.04.5 x86-64, ext4, glibc 2.35, Git 2.34.1 e Rust 1.94.1 | Aprovada | 13 testes passaram offline com dependências vendorizadas. O binário otimizado extraído do pacote identificou o símbolo Python e retornou projected para xattr. |

Comando da suíte local. `cargo test --locked --offline --manifest-path Cargo.toml`.

Benchmark de hidratação. `python planning/bench_hydrate.py target/release/foundry-meta.exe`. A coleta cobre o caminho incremental em fixture controlada.
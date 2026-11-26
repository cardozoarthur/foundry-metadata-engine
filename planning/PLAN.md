# Plano de engenharia do Metadata Engine

## Fatos confirmados

Git transporta a pasta .metadata na mesma árvore de código. O índice possui trava própria e a branch pode ser atualizada com compare-and-swap. Rascunhos pertencem ao worktree. Windows com NTFS e um remoto Git bare local estão disponíveis para testes.

## Hipóteses e decisões

A visibilidade dos remotos anunciados depende da configuração e das credenciais Git. Preparação para envio consulta todos os remotos configurados e os endpoints de push distintos. Visibilidade insuficiente ou refs compartilhadas recusam a reconstrução. A escolha por objetos Git e índice temporário permite comparar a árvore antes de mover refs. A projeção ADS/xattr é descartável e guarda identificadores. O motor usa um arquivo por snapshot e busca direta no primeiro estágio.

## Cálculos e orçamento

O teto de 256 KiB por registro implicaria até 2.621.440.000 bytes brutos em 10.000 registros no pior caso. A alteração de cinco arquivos entre 10.000 representa 0,05% da base. Essas são contas de dimensionamento, sem medição de latência ou compressão do pack. O orçamento de 2.000 tokens estimados limita o envelope JSON a 8.000 bytes.

## Entregas

A sequência verificável está em [TASKS.md](TASKS.md). A [matriz de validação](VALIDATION.md) registra o ambiente e os casos negativos.

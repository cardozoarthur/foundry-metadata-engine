# Entregas do Metadata Engine

```json
{
  "tasks": [
    {"id":"E1","delivery":"E1","deps":[],"artifacts":["src/cache.rs"],"status":"done"},
    {"id":"E2","delivery":"E2","deps":["E1"],"artifacts":["src/storage.rs","src/operations.rs","src/hooks.rs"],"status":"done"},
    {"id":"E3","delivery":"E3","deps":["E2"],"artifacts":["src/extract.rs","src/discovery.rs","src/annotation.rs"],"status":"done"},
    {"id":"E4","delivery":"E4","deps":["E3"],"artifacts":["src/publication.rs","src/apply.rs"],"status":"done"},
    {"id":"E5","delivery":"E5","deps":["E4"],"artifacts":["src","tests"],"status":"pending"},
    {"id":"E6","delivery":"E6","deps":["E5"],"artifacts":["planning/VALIDATION.md"],"status":"blocked","blocker":{"impact":"Falta executar a matriz de sistemas de arquivos e servidores Git","unblock_criterion":"Acesso a ambientes macOS, Linux e repositórios descartáveis nos provedores do RFC"}}
  ]
}
```

E5 cobre portabilidade de caminhos, recursos opcionais e casos Git ainda sem comprovação. E6 cobre homologação externa e benchmarks. Os estados E1 a E4 descrevem os recortes implementados nesta versão.

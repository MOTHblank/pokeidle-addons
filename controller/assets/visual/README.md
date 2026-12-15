# Imagens nativas do Moth Controller

## Ícones locais

Os ícones usados pelo controlador são extraídos da versão verificada de [pokeidle-upstream](https://github.com/MOTHblank/pokeidle-upstream) e incluídos diretamente no executável com `include_bytes!`.

- **33 arquivos PNG/GIF**, compartilhados por **50 IDs de Poké Bolas e itens**.
- Todos os ícones de **Auto Restock**: cinco Poké Bolas, sete poções/revives e a Golden Potion.
- Outros itens confirmados pelo catálogo do jogo, como pedras, discos e tokens.
- Nenhum sprite de Pokémon ou atlas de Pokémon é incluído. Esses recursos continuam usando o cache dinâmico existente.

Os arquivos ficam em `controller/assets/visual/bundled/`, preservando seus caminhos relativos do upstream. `manifest.json` registra a origem e o SHA-256 de cada recurso; `native_visual_assets.generated.rs` associa os IDs às imagens locais. Vários IDs podem compartilhar um único arquivo.

**O usuário não precisa baixar imagens nem configurar nada.** Ícones incluídos são carregados localmente na primeira exibição e as texturas são reutilizadas. Não há acesso à rede para esses ícones em condições normais. Itens novos ou não incluídos ainda podem usar o download sob demanda do site do jogo; o erro não interrompe a interface. O espelho remoto de `pokeidle-upstream` foi removido do runtime, pois o repositório é privado.

## Atualização dos ícones

Depois de atualizar uma cópia local de `pokeidle-upstream`, execute na raiz de `pokeidle-addons`:

```sh
python scripts/sync-native-visuals.py --upstream-dir ../pokeidle-upstream --local-only
```

O script valida os arquivos disponíveis, mantém os recursos locais cujo checksum não mudou e atualiza `manifest.json` e `native_visual_assets.generated.rs`. Para listar os IDs sem alterar arquivos:

```sh
python scripts/sync-native-visuals.py --upstream-dir ../pokeidle-upstream --local-only --dry-run
```

**Não use `--pokemon-index` para o conjunto de ícones locais:** o carregamento dinâmico de sprites deve permanecer independente.

Revise os direitos de uso e redistribuição dos arquivos de PokéIdle antes de publicar versões que contenham sua arte. O acesso aos arquivos do jogo não implica, por si só, licença para redistribuí-los.

## Cache de itens não incluídos

O cache de rede permanece disponível apenas para arquivos que não foram incluídos no executável:

- Windows: `%LOCALAPPDATA%\\Moth\\PokeIdle\\VisualCache`
- Linux: `$XDG_CACHE_HOME/moth-controller/visual` ou `~/.cache/moth-controller/visual`

A rede, a leitura de arquivos de cache e a decodificação de imagens baixadas são executadas fora da atualização normal da interface. Em caso de falha, o texto do item continua disponível.

## Referência de espécies e economia

O índice `pokedex-names.tsv` e os elos extras de evolução foram atualizados para o snapshot v1.542.6 (4eff4c4). Os IDs antigos de Hoenn continuam aceitos pelo normalizador Rust, sem duplicar linhas do índice. O Hunt Atlas continua carregando os catálogos públicos atuais do jogo, inclusive as mudanças de tipos Outland.

A tabela `upstream-hoenn-economy.tsv` contém 120 valores base de venda e chances por pedra de evolução extraídos de `shared/economia-hoenn.mjs`. A chance é armazenada em milésimos de ponto percentual (200 = 0,2%; 500 = 0,5%), sem bônus de loot. A tabela não substitui as chances de captura nem os preços de jogadores. Ao atualizar o upstream, compare essa tabela explicitamente; os preços base não podem ser inferidos dos valores brutos do catálogo.

### Golpes e Outland (v1.542.6)

`upstream-movesets-v1542.tsv` contém 13.264 golpes de 1.224 espécies, extraídos de `shared/golpes-planilhas.mjs` na ordem de precedência de `TABELAS` e das funções Mega/Outland. O cooldown segue `shared/cooldown-golpes.mjs`. A tabela anterior de v1.465.1 foi substituída. `upstream-outland-base.tsv` contém o mapa de nomes do upstream; variantes sem tabela própria herdam os seis atributos base e os golpes finais da espécie base, mantendo seus próprios tipos. Não copie golpes antigos de variantes removidas da planilha.

### Limites do cache em disco

O cache visual compartilhado tem orçamento de 64 MiB e 4.096 arquivos reconhecidos. Na inicialização, o worker remove fontes antigas `outfit-<id>.img/.json` e temporários abandonados; imagens finais e catálogos compartilhados são mantidos por recência de acesso. Novos outfits são baixados somente em memória para extrair a imagem estática. A gravação é opcional quando não há espaço ou a limpeza falha. Nenhum perfil Firefox, histórico, login ou configuração é removido. Arquivos desconhecidos e subpastas não são tocados.

### Identidade e precedência dos catálogos

`native_species.rs` centraliza aliases Hoenn (13000–13999) e Outland legado (10501–10547), sem alterar IDs de instância, looktypes ou formas distintas. A arte Outland herda o looktype da espécie base quando conhecido. O Atlas mescla campos parciais dos catálogos e aplica overrides de auditoria antes das planilhas v1.542.6, como `carregarCatalogoEspecies` no jogo; a herança Outland ocorre depois. Espécies sem planilha mantêm os golpes mesclados do catálogo.

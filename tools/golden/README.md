# Expected results from hakuraku

`core/tests/golden` holds made-up races and what hakuraku's own TypeScript says
about them. `core/tests/golden.rs` checks that the Rust port agrees.

To create the files again, for example after hakuraku has changed:

1. Copy `src`, `public` and `tsconfig.json` of
   [hakuraku](https://github.com/ayaliz/hakuraku) to an empty folder, together
   with `generate.mts`.
2. Install the packages that are needed:

   ```bash
   npm install @bufbuild/protobuf @msgpack/msgpack lodash memoize-one pako react react-bootstrap react-dom tsx
   ```

3. Outside of Vite there is no `import.meta.env`, so replace it:

   ```bash
   grep -rl "import.meta.env" src | xargs sed -i 's/import\.meta\.env/(globalThis as any).__env/g'
   ```

4. The script compares some steps in between, so export every function and class
   in `src/components/RaceDataPresenter/utils/witLottery.ts`.
5. Write the files:

   ```bash
   npx tsx generate.mts <this project>/core/tests/golden
   ```

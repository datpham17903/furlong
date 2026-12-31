// Builds synthetic races, runs hakuraku's own TypeScript on them and writes the
// input plus the expected results for core/tests/golden.rs.
//
// Run inside a prepared copy of hakuraku; see README.md next to this file.
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";

const outDir = process.argv[2];
if (!outDir) throw new Error("usage: tsx generate.mts <output directory>");

(globalThis as any).window = globalThis;
(globalThis as any).__env = { BASE_URL: "/" };
(globalThis as any).fetch = async (url: string) =>
    new Response(fs.readFileSync(path.join("public", String(url))));

const { default: GameData } = await import("./src/data/GameDataLoader");
const { default: DB } = await import("./src/data/UMDatabaseWrapper");
const { default: Shapes } = await import("./src/data/CourseShapeLoader");
await GameData.initialize();
await DB.initialize();
await Shapes.initialize();

const { deserializeFromBase64 } = await import("./src/data/RaceDataParser");
const { parseRaceFileText, parseStandardRaceJson, normalizeRaceJsonInput } =
    await import("./src/data/RaceJsonParser");
const { getCourseAptitudeFilters } = await import("./src/data/RaceConditions");
const { fromRaceHorseData, hydrateCompactRaceHorseData } = await import("./src/data/TrainedCharaData");
const { filterCharaSkills } = await import("./src/data/RaceDataUtils");
const { freezeHpAtFinish } = await import("./src/data/FinishHp");
const speed = await import("./src/components/RaceReplay/utils/speedCalculations");
const skillData = await import("./src/components/RaceReplay/utils/SkillDataUtils");
const { computeOtherEvents } = await import("./src/components/RaceReplay/utils/analysisUtils");
const tracks = await import("./src/components/RaceReplay/utils/guessTrackUtils");
const { useRaceDerivedData } = await import("./src/components/RaceReplay/hooks/useRaceDerivedData");
const { useWorldTransformEstimate } =
    await import("./src/components/RaceReplay/hooks/useWorldTransformEstimate");
const { computeCharaTableData } =
    await import("./src/components/RaceDataPresenter/components/CharaList/useCharaTableData");
const presenter = await import("./src/components/RaceDataPresenter/utils/RacePresenterUtils");
const lottery = await import("./src/components/RaceDataPresenter/utils/witLottery");
const { normalizeSeasonValue } = await import("./src/utils/season");

// ---------------------------------------------------------------- random input

let state = 0;
const random = () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const between = (low: number, high: number) => low + random() * (high - low);
const integer = (low: number, high: number) => Math.floor(between(low, high + 1));
const pick = <T,>(list: T[]): T => list[Math.floor(random() * list.length)];
const chance = (p: number) => random() < p;

const allSkills = Object.values(DB.skills);
const byEffect = (test: (type: number, value: number) => boolean) => allSkills
    .filter(s => s.conditionGroups.some(g => g.effects.some(e => test(e.type, e.value))))
    .map(s => s.id);
const pools = {
    speed: byEffect(t => t === 27 || t === 22),
    heal: byEffect((t, v) => t === 9 && v > 0),
    green: byEffect(t => t >= 1 && t <= 5),
    drain: byEffect((t, v) => t === 9 && v < 0),
    slow: byEffect(t => t === 21),
    lane: byEffect(t => t === 28),
    rush: byEffect(t => t === 13 || t === 29),
    any: allSkills.map(s => s.id),
};
const special = [
    200431, 200432, 200433, 202051, 202161, 202031, 202032, 110071, 910071, 200691, 200692,
    110301, 910301, 110351, 910351, 100711, 900711, 202151, 202391, 202421, 210101, 210061, 210062,
    210011, 210012, 210022, 210031, 210041, 210051, 210071, 210072, 210081, 210082, 100981,
].filter(id => skillData.getSkillDef(id));

type Member = {
    data: any; trained: any; stats: any; style: number; mood: number; skills: number[];
    delay: number; spurtOffset: number | null;
};

function makeMember(index: number, count: number, compact: boolean, distanceSlot: string): Member {
    const card = pick(Object.values(DB.cards));
    const chara = Math.floor(card.id / 100);
    const variation = card.id % 100;
    const unique = 100000 + 10000 * (variation - 1) + (chara - 1000) * 10 + 1;
    const skills = new Set<number>();
    if (skillData.getSkillDef(unique)) skills.add(unique);
    for (const [pool, share] of Object.entries({
        speed: 6, heal: 2, green: 2, drain: 1.2, slow: 1.2, lane: 1, rush: 0.7, any: 3,
    })) {
        const wanted = Math.round(between(0, share * 1.5));
        for (let i = 0; i < wanted; i++) skills.add(pick((pools as any)[pool]));
    }
    for (let i = integer(0, 4); i > 0; i--) skills.add(pick(special));
    const stat = () => integer(chance(0.1) ? 90 : 350, chance(0.3) ? 1900 : 1200);
    const stats = { speed: stat(), stamina: stat(), pow: stat(), guts: stat(), wiz: stat() };
    const aptitude = () => (chance(0.6) ? integer(6, 8) : integer(1, 8));
    const style = integer(1, 4);
    const data: any = {
        frame_order: index + 1,
        viewer_id: 1000 + integer(0, count),
        trained_chara_id: 500 + index,
        chara_id: chance(0.08) ? 1 : chara,
        card_id: card.id,
        mob_id: chance(0.1) ? 8000 + integer(1, 200) : 0,
        ...stats,
        running_style: style,
        motivation: integer(1, 5),
        gate_no: index + 1,
        popularity: integer(1, count),
        fan_count: integer(1000, 300000),
        skill_array: [...skills].map(id => ({ skill_id: id, level: integer(1, 6) })),
    };
    if (chance(0.8)) data.trainer_name = `Trainer ${index + 1}`;
    if (compact) {
        data.apt_distance = aptitude();
        data.apt_style = aptitude();
        data.apt_ground = aptitude();
    } else {
        for (const key of [
            "distance_short", "distance_mile", "distance_middle", "distance_long",
            "running_style_nige", "running_style_senko", "running_style_sashi",
            "running_style_oikomi", "ground_turf", "ground_dirt",
        ]) data[`proper_${key}`] = aptitude();
    }
    if (chance(0.3)) data.rank_score = integer(3000, 30000);
    else if (chance(0.5)) data.rarity = integer(1, 5);
    const factor = () => ({ factor_id: integer(100, 340) * 100 + integer(1, 3), level: integer(0, 3) });
    const trained = {
        viewer_id: data.viewer_id,
        trained_chara_id: data.trained_chara_id,
        card_id: card.id,
        support_card_list: Array.from({ length: 6 }, (_, i) => ({
            position: 6 - i,
            support_card_id: pick(Object.values(DB.supportCards)).id,
            limit_break_count: integer(0, 4),
            exp: 100,
        })),
        succession_chara_array: [10, 11, 12, 20, 21, 22, 30].map(position_id => ({
            position_id, card_id: pick(Object.values(DB.cards)).id, rank: 1,
            factor_info_array: Array.from({ length: integer(1, 5) }, factor),
        })),
    };
    return {
        data, trained, stats, style, mood: data.motivation, skills: [...skills],
        delay: 0, spurtOffset: chance(0.12) ? null : chance(0.6) ? between(0, 1) : between(0, 250),
    };
}

/** The same record as horseACT dumps it from the game's own classes. */
const actTrained = (trained: any) => ({
    "<SupportCardArray>k__BackingField": trained.support_card_list.map((c: any) => ({
        "<Position>k__BackingField": c.position, "<SupportCardId>k__BackingField": c.support_card_id,
        "<LimitBreakCount>k__BackingField": c.limit_break_count, "<Exp>k__BackingField": c.exp,
    })),
    "<SuccessionCharaList>k__BackingField": {
        _items: trained.succession_chara_array.map((p: any) => ({
            _positionId: p.position_id, "<CardId>k__BackingField": p.card_id,
            "<FactorDataArray>k__BackingField": p.factor_info_array.map((f: any) =>
                ({ FactorId: f.factor_id, Level: f.level })),
        })),
    },
});

// ----------------------------------------------------------- simulated running

type Frame = { time: number; horses: number[][] };
type Event = { time: number; type: number; params: number[] };

/** Start delays drawn the way the game does it, so that the seed can be matched. */
function drawStartDelays(members: Member[], seed: number) {
    const equipped = lottery.buildEquippedHorses(members.map(m => m.data), members.length);
    const lots = equipped.reduce((sum, horse) =>
        sum + horse.skills.filter(s => DB.hasSkillActivateLot(s.normalizedId)).length, 0);
    const base = lots + integer(0, 400);
    const samples = lottery.drawSamples(lottery.toSignedInt32(seed), base + members.length * 28);
    const abilities = lottery.calculateGateAbilitiesForBase(equipped, samples, base, lots);
    members.forEach((member, i) => {
        member.delay = lottery.startDelayF32(samples[base + i], abilities[i] ?? 0);
    });
    const won = new Map<string, boolean>();
    let lot = base - lots;
    for (const horse of equipped) {
        for (const skill of horse.skills) {
            const wins = !DB.hasSkillActivateLot(skill.normalizedId)
                || lottery.rollFor(samples[lot++], horse.wisdom).wonLottery;
            won.set(`${horse.frameOrder}:${skill.rawId}`, wins);
        }
    }
    return won;
}

function simulate(members: Member[], courseId: number, condition: number, seed: number, career: boolean) {
    const course = (GameData.courseData as any)[courseId];
    const distance: number = course.distance;
    const won = drawStartDelays(members, seed);
    const category = speed.getDistanceCategory(distance);
    const events: Event[] = [];
    type Effect = { start: number; end: number; speed: number };
    const runners = members.map((member, index) => {
        const trained = fromRaceHorseData(member.data);
        const runaway = member.skills.includes(202051) && won.get(`${index}:202051`)!;
        return {
            member, index, trained, runaway,
            distance: 0, speed: 0, lane: index * between(200, 500), laneTarget: between(0, 4000),
            hp: 0.8 * between(0.85, 1.05) * member.stats.stamina * 1.0 + distance,
            maxHp: 0, effects: [] as Effect[], finish: 0, plan: [] as { at: number; id: number }[],
            rush: [between(5, 15), 0, 0], downhill: false, mode: 1, modeUntil: 0, duel: 1e9, struggle: 1e9,
            duelEnd: 1e9, passives: { speed: 0, stamina: 0, power: 0, guts: 0, wisdom: 0 } as any,
            spurtStart: member.spurtOffset === null ? -1 : distance * 2 / 3 + member.spurtOffset,
        };
    });
    type Runner = (typeof runners)[number];
    const fire = (runner: Runner, id: number, time: number) => {
        const def = skillData.getSkillDef(id);
        const group = def ? integer(0, Math.max(0, def.conditionGroups.length - 1)) : 0;
        const base = def?.conditionGroups[group]?.baseTime ?? 0;
        const reported = chance(0.03) ? -1 : base > 0 ? Math.round(base * distance / 1000) : 0;
        let mask = 0;
        const hits = chance(0.7) ? 0.35 : 0;
        for (const other of runners) if (chance(hits)) mask |= 1 << other.index;
        const params = [runner.index, id, reported, group, mask];
        events.push({ time: Math.fround(time), type: 3, params });
        const seconds = skillData.getSkillDurationSecs(id, distance, time, reported, group);
        const level = runner.trained.skills.find(s => s.skillId === id)?.level;
        const gain = skillData.getActiveSpeedModifier(id, group, level as any, runner.trained as any) || 0;
        if (reported !== -1) runner.effects.push({ start: time, end: time + seconds, speed: gain });
        const heal = def?.conditionGroups[group]?.effects.filter(e => e.type === 9)
            .reduce((sum, e) => sum + e.value / 10000, 0) ?? 0;
        if (heal > 0) runner.hp = Math.min(runner.maxHp, runner.hp + runner.maxHp * heal);
        const slow = skillData.getActiveSpeedDebuff(id, group) || 0;
        for (const other of runners) {
            if (!(mask & (1 << other.index)) || other === runner) continue;
            if (heal < 0) other.hp = Math.max(0, other.hp + other.maxHp * heal);
            if (slow) other.effects.push({ start: time, end: time + seconds, speed: -slow });
        }
        if (time === 0) {
            const mods = skillData.getPassiveStatModifiers(id, group) as any;
            for (const key of Object.keys(runner.passives)) runner.passives[key] += mods[key] || 0;
        }
    };
    for (const runner of runners) {
        runner.maxHp = runner.hp;
        if (chance(0.25)) runner.rush = [between(5, 25), pick([3, 6, 9, 12]), integer(1, 4)];
        for (const id of runner.member.skills) {
            if (!won.get(`${runner.index}:${id}`) && chance(0.95)) continue;
            if (chance(0.2)) continue;
            const green = pools.green.includes(id) || id === 202051 || id === 202161;
            if (green) fire(runner, id, 0);
            else {
                runner.plan.push({ at: between(0.02, 0.98) * distance, id });
                if (chance(0.05)) runner.plan.push({ at: between(0.02, 0.98) * distance, id });
            }
        }
        if (career) for (const key of Object.keys(runner.passives)) runner.passives[key] += 400;
    }

    const dt = 1 / 15;
    const frames: Frame[] = [];
    const step = pick([4, 8, 8, 15]);
    const record = (time: number) => frames.push({
        time,
        horses: runners.map(r => {
            const rushing = r.rush[1] > 0 && time >= r.rush[0] && time < r.rush[0] + r.rush[1];
            const close = runners.find(o => o !== r && o.distance > r.distance && o.distance - r.distance < 2);
            return [
                r.distance, Math.round(Math.min(Math.max(r.lane, 0), 9999)), Math.round(r.speed * 100),
                Math.max(0, Math.round(r.hp)), rushing ? r.rush[2] : 0,
                close && chance(0.6) ? close.index : -1,
            ];
        }),
    });
    record(0);
    for (let tick = 1; tick < 15 * 400; tick++) {
        const time = tick * dt;
        const leader = Math.max(...runners.map(r => r.distance));
        for (const r of runners) {
            for (const planned of r.plan.filter(p => p.at <= r.distance)) fire(r, planned.id, time - dt / 2);
            r.plan = r.plan.filter(p => p.at > r.distance);
            const grade = course.slopes.find((s: any) =>
                r.distance >= s.start && r.distance < s.start + s.length)?.slope ?? 0;
            const inSpurt = r.spurtStart > 0 && r.distance >= r.spurtStart;
            if (tick % 15 === 0) {
                r.downhill = grade < 0 && chance(0.55);
                if (time > r.modeUntil && r.distance < distance * 10 / 24 && chance(0.25)) {
                    r.mode = pick([1, 1.04, 1.05, 0.915]);
                    r.modeUntil = time + between(0.4, 4);
                    if (r.mode === 0.915 && chance(0.3)) r.modeUntil = time + between(0.15, 0.6);
                }
                if (chance(0.15)) r.laneTarget = between(0, 5000);
            }
            if (time > r.modeUntil || r.distance >= distance * 10 / 24) r.mode = 1;
            const target = speed.calculateTargetSpeed({
                courseDistance: distance, currentDistance: r.distance,
                speedStat: r.trained.speed, wisdomStat: r.trained.wiz, powerStat: r.trained.pow,
                gutsStat: r.trained.guts, staminaStat: r.trained.stamina,
                strategy: r.member.style,
                distanceProficiency: r.trained.properDistances[category] ?? 1,
                strategyProficiency: r.trained.properRunningStyles[r.runaway ? 1 : r.member.style] ?? 7,
                mood: r.member.mood, isOonige: r.runaway, inLastSpurt: inSpurt, slope: grade,
                greenSkillBonuses: r.passives, activeSpeedBuff: 0, courseId,
            } as any).base;
            let wanted = target * r.mode;
            for (const e of r.effects) if (time >= e.start && time < e.end) wanted += e.speed;
            if (r.downhill) wanted += 0.3 + Math.abs(grade / 10000) / 10;
            if (time >= r.duel && time < r.duelEnd) wanted += Math.pow(200 * r.member.stats.guts, 0.708) * 0.0001;
            if (r.hp <= 0) wanted = 16;
            if (time < r.member.delay) wanted = 0;
            const change = (wanted > r.speed ? (r.speed < 13 ? 12 : 0.6) : -1.2) * dt;
            r.speed = Math.abs(wanted - r.speed) < Math.abs(change) ? wanted : r.speed + change;
            if (time <= dt * 1.5 && r.member.delay > dt) r.speed = 0;
            const before = r.distance;
            r.distance += r.speed * dt * (chance(0.2) ? between(0.99, 1) : 1);
            r.lane += Math.min(Math.max(r.laneTarget - r.lane, -60), 60);
            const rushing = r.rush[1] > 0 && time >= r.rush[0] && time < r.rush[0] + r.rush[1];
            r.hp -= speed.calculateReferenceHpConsumption(r.speed, distance) * dt
                * (r.downhill ? 0.4 : 1) * (r.mode === 0.915 ? 0.6 : 1) * (rushing ? 1.6 : 1);
            r.hp = Math.max(0, r.hp);
            if (!r.finish && r.distance >= distance) {
                r.finish = time - dt + dt * (distance - before) / (r.distance - before);
            }
            if (r.duel > time && r.distance > distance * 0.72 && r.distance < distance && chance(0.01)
                && runners.some(o => o !== r && Math.abs(o.distance - r.distance) < 4)) {
                r.duel = time;
                r.duelEnd = chance(0.5) ? 1e9 : time + between(1, 6);
                events.push({ time: Math.fround(time), type: 5, params: [r.index] });
            }
            if (r.struggle > time && r.member.style === 1 && time > 5 && r.distance < distance / 5 && chance(0.01)) {
                r.struggle = time;
                events.push({ time: Math.fround(time), type: 4, params: [r.index] });
            }
            if (chance(0.0004)) {
                events.push({ time: Math.fround(time), type: integer(6, 10), params: [r.index] });
            }
        }
        if (tick < 3 || tick % step === 0) record(time);
        if (runners.every(r => r.finish) && tick % step === 0 && leader > distance + 40) break;
    }
    events.sort((a, b) => a.time - b.time);
    const order = [...runners].sort((a, b) => a.finish - b.finish);
    const results = runners.map(r => ({
        order: order.indexOf(r), time: r.finish * 1.18, diff: 0.1, delay: r.member.delay,
        guts: 1, wit: 2, spurt: r.spurtStart, style: r.member.style, defeat: 0, raw: r.finish,
    }));
    return { frames, results, events };
}

type Sim = ReturnType<typeof simulate>;

class Writer {
    parts: Buffer[] = [];
    add(size: number, write: (b: Buffer) => void) { const b = Buffer.alloc(size); write(b); this.parts.push(b); }
    i32(...v: number[]) { for (const x of v) this.add(4, b => b.writeInt32LE(x | 0)); }
    f32(v: number) { this.add(4, b => b.writeFloatLE(v)); }
    u16(...v: number[]) { for (const x of v) this.add(2, b => b.writeUInt16LE(x)); }
    i8(...v: number[]) { for (const x of v) this.add(1, b => b.writeInt8(x)); }
}

function frameRows(w: Writer, sim: Sim) {
    for (const frame of sim.frames) {
        w.f32(frame.time);
        for (const [distance, lane, speed, hp, rush, block] of frame.horses) {
            w.f32(distance); w.u16(lane, speed, hp); w.i8(rush, block);
        }
    }
}

function resultRow(w: Writer, r: Sim["results"][number]) {
    w.i32(r.order); w.f32(r.time); w.f32(r.diff); w.f32(r.delay);
    w.i8(r.guts, r.wit); w.f32(r.spurt); w.i8(r.style); w.i32(r.defeat); w.f32(r.raw);
}

function encode(sim: Sim, japanese: boolean): string {
    const count = sim.results.length;
    const w = new Writer();
    if (japanese) {
        // 4 + 4 header bytes, race struct, padding; frames start at byte 32.
        w.i32(4, 100000009); w.f32(12); w.i32(count, 12, 39, 0, 0);
        frameRows(w, sim);
        w.i32(0, 0, 0);
        for (const r of sim.results) { resultRow(w, r); w.i32(0, 1); w.i8(1, 2, 3, 4, 5); }
        w.i32(0, sim.events.length); w.u16(5);
        for (const e of sim.events) {
            w.f32(e.time); w.i8(e.type, e.params.length); w.i32(...e.params); w.i8(0, 0, 0);
        }
    } else {
        w.i32(4, 100000002); w.f32(12); w.i32(count, 12, 31, 0);
        w.i32(sim.frames.length, 4 + count * 12);
        frameRows(w, sim);
        w.i32(0);
        for (const r of sim.results) resultRow(w, r);
        w.i32(0, sim.events.length);
        for (const e of sim.events) {
            w.u16(6 + e.params.length * 4);
            w.f32(e.time); w.i8(e.type, e.params.length); w.i32(...e.params);
        }
    }
    const raw = Buffer.concat(w.parts);
    return (chance(0.5) ? zlib.gzipSync(raw) : zlib.deflateSync(raw)).toString("base64");
}

// --------------------------------------------------------------- race files

type Kind = "api" | "compact" | "packet" | "room" | "act" | "legacy" | "teams";
type Options = { kind: Kind; seed: number; japanese?: boolean; career?: boolean; teams?: boolean };

function buildFile({ kind, seed, japanese = false, career = false, teams = false }: Options) {
    state = seed;
    const instances = Object.entries(DB.raceInstanceCourseSetId)
        .filter(([, id]) => (GameData.courseData as any)[id])
        // hakuraku misreads replays in the Japanese layout that run past 200 s.
        .filter(([, id]) => !japanese || (GameData.courseData as any)[id].distance <= 2600);
    const build = (members: Member[] | null) => {
        const [instance, courseId] = pick(instances);
        const course = (GameData.courseData as any)[courseId];
        const list = members ?? Array.from({ length: integer(6, 18) }, (_, i) => i)
            .map((i, _, all) => makeMember(i, all.length, kind === "compact", ""));
        if (teams) list.forEach((m, i) => { m.data.team_id = 1 + (i % 3); });
        const condition = integer(1, 4);
        const randomSeed = integer(-2147483648, 2147483647);
        const sim = simulate(list, courseId as number, condition, randomSeed, career);
        return { instance: Number(instance), courseId, course, list, condition, randomSeed, sim };
    };
    const race = build(null);
    const shared = {
        race_instance_id: race.instance, season: integer(1, 5), weather: integer(1, 4),
        ground_condition: race.condition, random_seed: race.randomSeed,
    };
    const horses = race.list.map(m => m.data);
    const scenario = encode(race.sim, japanese);
    const type = career ? "Single" : "Champions";
    const api = {
        ...shared, race_type: type, horseACT_version: "1.1.7",
        race_horse_data_array: horses, race_scenario: scenario,
        trained_chara_array: race.list.map(m => m.trained),
    };
    switch (kind) {
        case "api": case "compact": return JSON.stringify(api);
        case "packet": return JSON.stringify({
            horseACT_version: "1.1.7",
            data: {
                race_horse_data_array: horses, trained_chara_array: api.trained_chara_array,
                room_info: { ...shared, race_scenario: scenario, race_type: 8 },
            },
        });
        case "room": return JSON.stringify({
            schema: "room_match_race_raw/v1",
            room_info: { race_instance_id: race.instance },
            race: { ...api, race_instance_id: null, race_type: null },
        });
        case "legacy": return [
            // No race instance, so the course has to be guessed from the distance.
            JSON.stringify(horses), scenario, JSON.stringify({ ...shared, race_instance_id: undefined }),
        ].join("\r\n");
        case "act": return JSON.stringify({
            horseACT_version: "1.1.5",
            "<RaceCourseSet>k__BackingField": { Id: race.courseId },
            "<SimDataBase64>k__BackingField": scenario,
            "<RandomSeed>k__BackingField": race.randomSeed,
            "<RaceType>k__BackingField": type,
            "<GroundCondition>k__BackingField": ["", "Good", "Soft", "Hard", "Bad"][race.condition],
            "<Weather>k__BackingField": "Cloudy",
            "<Season>k__BackingField": "Fall",
            "<PlayerTeamMemberArray>k__BackingField": [{ horseIndex: 2 }],
            "<RaceHorse>k__BackingField": race.list.map(m => ({
                _responseHorseData: m.data,
                charaName: DB.charas[m.data.chara_id]?.name ?? "Someone Else",
                "<TrainedCharaData>k__BackingField": chance(0.1) ? null : actTrained(m.trained),
            })),
        });
        case "teams": {
            const races = [race, build(null), build(null)];
            return JSON.stringify({
                horseACT_version: "1.1.7",
                race_start_params_array: races.map((r, i) => ({
                    round: i + 1, race_instance_id: r.instance, season: 2, weather: 1,
                    ground_condition: r.condition, random_seed: r.randomSeed,
                    race_horse_data_array: r.list.map(m => m.data),
                })),
                race_result_array: races.map((r, i) => ({
                    round: i + 1, race_scenario: encode(r.sim, false), win_type: 1,
                    team_total_score: 12345 * (i + 1) * 7,
                    chara_result_array: r.list.map(m => ({
                        trained_chara_id: m.data.trained_chara_id, frame_order: m.data.frame_order,
                        finish_order: 1,
                    })),
                })),
            });
        }
    }
}

// ------------------------------------------------------ hakuraku's own results

type View = {
    label?: string; horses: any[]; sim: any; course?: number; type?: string; details?: any;
    lane?: number; seed?: number; player?: number; version?: string;
};

/** Mirrors parseTeamTrialRace in RaceDataPage.tsx, which is not exported. */
function teamTrial(json: any, index: number): View {
    const start = json.race_start_params_array[index];
    const result = json.race_result_array[index];
    const sim = deserializeFromBase64(result.race_scenario);
    const course = DB.raceInstanceCourseSetId[Number(start.race_instance_id)];
    const courseAptitudeFilters = getCourseAptitudeFilters(course);
    const byId = new Map(result.chara_result_array.map((r: any) => [r.trained_chara_id, r]));
    const horses = start.race_horse_data_array.map((horse: any) => ({
        ...hydrateCompactRaceHorseData(horse, { courseAptitudeFilters }),
        frame_order: (byId.get(horse.trained_chara_id) as any).frame_order,
    })).sort((a: any, b: any) => a.frame_order - b.frame_order);
    return {
        label: `Race ${result.round} - ${result.team_total_score.toLocaleString("en-US")} pts`,
        horses, sim, course, seed: start.random_seed, type: "Team Trials", version: json.horseACT_version,
        details: {
            condition: start.ground_condition?.toString(), weather: start.weather?.toString(),
            season: normalizeSeasonValue(start.season)?.toString(),
        },
    };
}

function parse(text: string): View[] {
    const json = parseRaceFileText(text);
    const normalized = normalizeRaceJsonInput(json);
    if (normalized.race_start_params_array) {
        return normalized.race_start_params_array.map((_: any, i: number) => teamTrial(normalized, i));
    }
    const p: any = parseStandardRaceJson(json);
    if (p.error) throw new Error(p.error);

    return [{
        horses: p.horseInfo, sim: deserializeFromBase64(p.raceScenario), course: p.detectedCourseId,
        type: p.raceType, details: p.trackDetails, lane: p.laneDistanceMax, seed: p.randomSeed,
        player: p.playerFrameOrder, version: p.horseActVersion,
    }];
}

function runHooks<T>(hook: () => T): T {
    let result: T;
    renderToStaticMarkup(React.createElement(() => { result = hook(); return null; }));
    return result!;
}

const spans = (byRunner: Record<number, any[]>, count: number) => Array.from({ length: count },
    (_, i) => (byRunner[i] ?? []).map(e => [e.name, e.time, e.duration]));

function expected(view: View, forceCourse?: number) {
    const sim: any = freezeHpAtFinish(view.sim, undefined).raceData;
    const count = sim.horseResult.length;
    const distance = presenter.calculateRaceDistance(sim);
    const available = tracks.getAvailableTracks(distance);
    const guess = tracks.guessTrackId(view.course, distance, available);
    const course = forceCourse ?? (guess.id ? Number(guess.id) : undefined);
    const condition = presenter.parseGroundCondition(view.details?.condition);
    const activations: Record<number, any[]> = {};
    for (let i = 0; i < count; i++) {
        activations[i] = filterCharaSkills(sim, i).map(e => ({
            time: e.frameTime, name: DB.skillNameWithEnglishFallback(e.param[1]), param: e.param,
        }));
    }
    const other = computeOtherEvents(sim, view.horses, course, activations, distance, condition);
    const rows = computeCharaTableData(
        view.horses, sim, course, activations, other, view.type, condition, view.seed);
    const derived = runHooks(() => useRaceDerivedData(
        sim, sim.frame, view.horses, activations, other, distance, course ? String(course) : null,
        { heuristics: false }, view.type, condition));
    const modes = runHooks(() => useRaceDerivedData(
        sim, sim.frame, view.horses, activations, other, distance, course ? String(course) : null,
        { heuristics: true }, view.type, condition));
    const loss = runHooks(() => useWorldTransformEstimate(
        sim.frame, course ? String(course) : null, view.lane));
    const drawn = lottery.computeRaceSkillLottery(view.horses, sim, view.seed, view.type);
    const extra = (all: any, base: any) => Array.from({ length: count }, (_, i) =>
        (all[i] ?? []).slice((base[i] ?? []).length).map((e: any) => [e.name, e.time, e.duration]));
    return {
        label: view.label ?? null,
        distance, course: course ?? null, courseStatus: guess.status,
        available: available.map(t => [Number(t.id), t.name]),
        seed: view.seed ?? null, type: view.type == null ? null : String(view.type), condition: condition ?? null,
        weather: view.details?.weather ?? null, season: view.details?.season ?? null,
        lane: view.lane ?? null, player: view.player ?? null, version: view.version ?? null,
        sim: {
            version: sim.header.version, frames: sim.frame.length, events: sim.event.length,
            sums: sim.frame.map((f: any) => [f.time, ...["distance", "lanePosition", "speed", "hp",
                "temptationMode", "blockFrontHorseIndex"].map(k =>
                f.horseFrame.reduce((s: number, h: any, i: number) => s + h[k] * (i + 1), 0))]),
            results: sim.horseResult.map((r: any) => [r.finishOrder, r.finishTimeRaw, r.startDelayTime,
                r.lastSpurtStartDistance, r.runningStyle]),
            eventSum: sim.event.reduce((s: number, e: any) => s + e.event.frameTime * e.event.type
                + e.event.param.reduce((a: number, b: number) => a + b, 0), 0),
        },
        other: spans(other, count),
        warnings: extra(derived.combinedOtherEvents, other),
        modes: extra(modes.combinedOtherEvents, derived.combinedOtherEvents),
        laneLoss: loss ? loss.cumulativeLossByFrame.at(-1) : null,
        lottery: drawn?.streamVerified ? {
            base: drawn.measuredBase,
            sections: [...drawn.sectionWitRollsByFrameOrder.values()].map(r => r.reduce((a, b) => a + b, 0)),
            rushed: [...drawn.rushedByFrameOrder.values()].map(r =>
                [r.wisdomFinal, r.enableRoll, r.thresholdModifier, r.threshold, r.section ?? null]),
            skills: [...drawn.byFrameOrder.values()].map(m => [...m].map(([id, r]) =>
                [id, r.category, r.roll ?? null, r.perThreshold, r.triggeredBy564, r.retriggered])),
        } : null,
        rows: rows.map((r: any) => ({
            index: r.frameOrder - 1, finish: r.finishOrder, name: r.displayName ?? null,
            subLabel: r.subLabel ?? null, mood: r.motivation, rankScore: r.trainedChara.rankScore,
            stats: ["speed", "stamina", "pow", "guts", "wiz"].map(k => r.trainedChara[k]),
            skills: r.trainedChara.skills.map((s: any) => [s.skillId, s.level]),
            style: r.horseResultData.runningStyle,
            deck: r.deck.map((c: any) => [c.position, c.id, c.lb]),
            parents: r.parents.map((p: any) =>
                [p.positionId, p.cardId, p.factors.map((f: any) => [f.id, f.level])]),
            points: r.totalSkillPoints, lateStart: r.isLateStart,
            target: r.lastSpurtTargetSpeed, truncated: r.lastSpurtTargetSpeedTruncatedLateRaceBase,
            observed: r.maxAdjustedSpeed, observedTime: r.maxAdjustedSpeedTime,
            hpOutcome: r.hpOutcome ?? null, hpLate: r.hpAtPhase3Start ?? null,
            required: r.requiredSpurtHp ?? null,
            hits: (r.hpDebuffHits ?? []).map((h: any) => [h.skillId, h.casterFrameOrder - 1, h.time,
                h.drainRatio, h.estimatedHpDrain, !!h.isSelfCost, h.isLateRace]),
            rushedDuration: r.rushedDuration ?? 0,
            rushed: (r.rushedEvents ?? []).map((e: any) => [e.name, e.time, e.duration]),
            restraint: !!r.rushedPreventedByRestraint,
            impacts: [...(r.debuffSpurtImpacts ?? [])].map(([id, list]: any) =>
                [id, list.map((i: any) => [i.targetFrameOrder - 1, i.estimatedHpDrain])]),
            dueling: r.duelingTime ?? 0, downhill: r.downhillModeTime ?? 0,
            downhillEarly: r.downhillModeTimePreLate ?? 0, downhillLate: r.downhillModeTimeLate ?? 0,
            paceUp: r.paceUpTime ?? 0, paceDown: r.paceDownTime ?? 0,
            gap: r.finishDistanceToPrev ?? null,
            counts: [...r.activatedSkillCounts].sort((a, b) => a[0] - b[0]),
            events: r.skillEvents.map((e: any) => [e.skillId, e.name, e.isMode ? null : e.time,
                e.durationSecs, e.startDistance, e.endDistance, e.isInstant, e.iconId ?? null,
                (e.segments ?? []).map((s: any) => [s.startDistance, s.endDistance])]),
            positions: (r.positionHistory ?? []).map((p: any) => [p.startDistance, p.endDistance, p.rank]),
        })),
    };
}

// The date decides which cup is guessed when a file does not name its course.
const RealDate = Date;
const now = RealDate.parse("2026-06-15T00:00:00Z");
(globalThis as any).Date = class extends RealDate {
    constructor(...args: any[]) { super(...(args.length ? args : [now]) as [any]); }
    static now() { return now; }
};

const cases: Options[] = [
    { kind: "api", seed: 11 },
    { kind: "api", seed: 12, career: true },
    { kind: "api", seed: 13, teams: true },
    { kind: "api", seed: 14, teams: true, japanese: true },
    { kind: "compact", seed: 15 },
    { kind: "packet", seed: 16 },
    { kind: "room", seed: 17, teams: true },
    { kind: "act", seed: 18, career: true },
    { kind: "act", seed: 19 },
    { kind: "legacy", seed: 20 },
    { kind: "teams", seed: 21, teams: true },
    ...Array.from({ length: Number(process.argv[3] ?? 0) }, (_, i): Options => ({
        kind: i % 2 ? "api" : "act", seed: 1000 + i, career: i % 5 === 0, teams: i % 3 === 0,
        japanese: i % 7 === 6,
    })),
];
fs.mkdirSync(outDir, { recursive: true });
for (const options of cases) {
    const input = buildFile(options)!;
    const result = parse(input).map(view => expected(view));
    const name = `${options.kind}_${options.seed}`;
    const write = (suffix: string, text: string) =>
        fs.writeFileSync(path.join(outDir, `${name}.${suffix}.gz`), zlib.gzipSync(text, { level: 9 }));
    write("input", input);
    write("expected", JSON.stringify(result));
    const rows = result.flatMap(r => r.rows);
    console.log(name, `${result[0].distance}m`, `${rows.length} rows`,
        `lottery ${result.every(r => r.lottery) ? "matched" : "NOT matched"}`,
        `duels ${result.flatMap(r => r.other.flat()).length}`,
        `modes ${result.flatMap(r => r.modes.flat()).length}`,
        `hits ${rows.reduce((s, r) => s + r.hits.length, 0)}`);
}

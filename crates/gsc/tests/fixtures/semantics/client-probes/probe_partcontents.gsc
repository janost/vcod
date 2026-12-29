//	What United Offensive's lump-24 terrain partitions stop, by the contents
//	word of their material (bsp-ibsp59-format.md, "Soup-side content words"):
//	0x2080 trims, a 0x2082 tree card, 0x10 windows, 0x20032080 and 0x20032090
//	fences, 0x20000020 water, 0x2, 0x20001000 and 0x20030000. Every site has
//	open air on both sides. Without a client, per site of the map:
//
//	PROBE point <word> <from> <to> <fraction> <position>	bulletTrace, both ways
//	PROBE item <word> <spot> <origin 3 s later>	a weapon dropped on a level one
//
//	With an axis (`--probe-weapon kar98k_mp`) and an allied client, tied to
//	script_origins about each upright site (`probe_part`):
//
//	blast	radiusDamage 20 units behind the face, the allied one 45 in front;
//		then the same distance in front of it, the control
//	round	the axis client (`--probe-uo-weapon direct`) fires three times 60
//		units in front of the face at the allied one 40 behind it, then
//		the two change places
//	frag	the axis client (`direct` too) throws at the face from 90 units
//		in front
//
//	walk	the axis client (`direct`) runs and jumps at a 0x10 window of
//		mp_kharkov with nothing solid behind it, from 40 units in front
//
//	PROBE walk <time> <origin>
//	PROBE phase <time> <word> <name>
//	PROBE hit <time> <mod> <damage>
//	PROBE miss <time> <entity number> <origin>
//
//	The callback takes no health.
//	Recipe, per map: tests/fixtures/patch/partcontents-uo.txt.

main()
{
	precacheItem("kar98k_mp");
	precacheItem("fraggrenade_mp");
	thread run();
	maps\mp\gametypes\tdm::main();
	level.callbackPlayerDamage = ::log_damage;
}

log_damage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc)
{
	logPrint("PROBE hit " + gettime() + " " + sMeansOfDeath + " " + iDamage + "\n");
}

//	A face's word, its outward normal (level) and a point on it.
wall(word, h, m)
{
	i = level.walls.size;
	level.walls[i]["word"] = word;
	level.walls[i]["h"] = h;
	level.walls[i]["m"] = m;
}

flat(word, s)
{
	i = level.flats.size;
	level.flats[i]["word"] = word;
	level.flats[i]["s"] = s;
}

off(w, d, z)
{
	h = w["h"];
	return w["m"] + (h[0] * d, h[1] * d, z);
}

point(word, s, e)
{
	t = bullettrace(s, e, false, undefined);
	logPrint("PROBE point " + word + " " + s + " " + e + " " + t["fraction"] + " " + t["position"] + "\n");
}

sites()
{
	map = getcvar("mapname");
	level.walls = [];
	level.flats = [];
	if (map == "mp_arnhem")
	{
		wall("0x2080", (-1, 0, 0), (2688, -1002.6667, 234.66667));
		wall("0x20032080", (0.9898547, 0.14208387, 0), (-1062.3705, 2594.0261, 518));
		wall("0x20032090", (-0.85941297, -0.51128227, 0), (-1380.1371, 2292.3542, 343.33334));
		wall("0x20030000", (-1, 0, 0), (2692, 2665.3333, 376));
		flat("0x2080", (2837.3333, 5125.3335, 408));
		flat("0x20000020", (-8212.667, -4507.3335, -16));
	}
	else if (map == "mp_foy")
	{
		wall("0x2082", (0.7568483, 0.6535906, 0), (-6456.68, 2781.624, 617.3333));
		wall("0x2", (0.91578823, -0.40166152, 0), (-3274.667, 10912, 736));
	}
	else if (map == "mp_kharkov")
	{
		wall("0x10", (0.97945714, -0.20165294, 0), (-3800.6667, -4566.6665, 352));
		wall("0x20032080", (0, -1, 0), (-145.33333, 4344.6665, 265.33334));
	}
	else if (map == "mp_sicily")
	{
		wall("0x10", (-0.84339094, -0.53730047, 0), (-2460.2705, 645.2298, 1304));
		flat("0x20000020", (-11275, -8400.667, 592));
	}
	else if (map == "mp_italy")
		flat("0x20001000", (207.61742, -62.082176, 94.430664));
	else if (map == "mp_rhinevalley")
		flat("0x20000020", (-8096, 1034.6666, 776));
}

run()
{
	wait 1;
	sites();
	for (i = 0; i < level.walls.size; i++)
	{
		w = level.walls[i];
		point(w["word"], off(w, 40, 0), off(w, -24, 0));
		point(w["word"], off(w, -24, 0), off(w, 40, 0));
	}
	items = [];
	for (i = 0; i < level.flats.size; i++)
	{
		f = level.flats[i];
		point(f["word"], f["s"], f["s"] - (0, 0, 64));
		point(f["word"], f["s"] - (0, 0, 64), f["s"]);
		items[i] = spawn("mpweapon_kar98k", f["s"]);
	}
	wait 3;
	for (i = 0; i < level.flats.size; i++)
	{
		at = "gone";
		if (isdefined(items[i]))
			at = items[i].origin;
		logPrint("PROBE item " + level.flats[i]["word"] + " " + level.flats[i]["s"] + " " + at + "\n");
	}
	part = getcvar("probe_part");
	if (part == "")
	{
		logPrint("PROBE done\n");
		return;
	}
	while (!isdefined(player("axis")) || !isdefined(player("allies")))
		wait 0.05;
	wait 1;
	if (part == "walk")
	{
		walk((-3766.155, -4597.3994, -122), (-3844.5116, -4581.2672, -122));
		logPrint("PROBE done\n");
		return;
	}
	level.s = spawn("script_origin", (0, 0, 0));
	level.v = spawn("script_origin", (0, 0, 0));
	player("axis") thread tie(level.s);
	player("allies") thread tie(level.v);
	if (part != "blast")
		in(0);
	for (i = 0; i < level.walls.size; i++)
	{
		w = level.walls[i];
		if (part == "blast")
		{
			place(w, 400, 45, -30);
			blast(w, "behind", -20);
			blast(w, "front", 110);
		}
		else if (part == "round")
		{
			place(w, 60, -40, -60);
			rounds(w, "front");
			place(w, -40, 60, -60);
			rounds(w, "back");
		}
		else
			frag(w);
	}
	logPrint("PROBE done\n");
}

player(team)
{
	players = getentarray("player", "classname");
	for (i = 0; i < players.size; i++)
	{
		p = players[i];
		if (isdefined(p.sessionstate) && p.sessionstate == "playing" && p.pers["team"] == team)
			return p;
	}
	return undefined;
}

tie(to)
{
	self setorigin(to.origin);
	self linkto(to);
	for (;;)
	{
		self.health = 100;
		if (isdefined(level.aim))
			self setplayerangles(level.aim);
		wait 0.05;
	}
}

//	The shooter `s` and the victim `v` units in front of the face, feet `z` off
//	its point, the shooter looking at it.
place(w, s, v, z)
{
	level.s.origin = off(w, s, z);
	level.v.origin = off(w, v, z);
	level.aim = vectortoangles(w["m"] - off(w, s, z + 60));
	wait 1.5;
}

phase(w, name)
{
	logPrint("PROBE phase " + gettime() + " " + w["word"] + " " + name + " " + player("axis").origin + " " + player("allies").origin + "\n");
}

blast(w, name, d)
{
	phase(w, "blast_" + name);
	radiusDamage(off(w, d, 0), 200, 20, 20);
	wait 1;
}

in(buttons)
{
	player("axis") iprintln("PROBE_IN " + buttons + " 0 0");
}

rounds(w, name)
{
	phase(w, "round_" + name);
	player("axis") setWeaponSlotClipAmmo("primary", 5);
	for (i = 0; i < 3; i++)
	{
		in(1);
		wait 0.1;
		in(0);
		wait 2;
	}
}

walk(at, to)
{
	p = player("axis");
	p setorigin(at);
	level.aim = vectortoangles(to - at);
	for (i = 0; i < 160; i++)
	{
		p setplayerangles(level.aim);
		if (i >= 20 && i % 30 == 20)
			p iprintln("PROBE_IN 0 0 127 127 0");
		else if (i >= 20 && i % 30 == 24)
			p iprintln("PROBE_IN 0 0 0 127 0");
		if (i >= 20)
			logPrint("PROBE walk " + gettime() + " " + p.origin + "\n");
		wait 0.05;
	}
}

frag(w)
{
	place(w, 90, 400, -60);
	phase(w, "frag");
	player("axis") setWeaponSlotWeapon("grenade", "fraggrenade_mp");
	player("axis") setWeaponSlotClipAmmo("grenade", 3);
	player("axis") switchToWeapon("fraggrenade_mp");
	wait 1.5;
	in(1);
	for (i = 0; i < 140; i++)
	{
		if (i == 20)
			in(0);
		ms = getentarray("grenade", "classname");
		for (j = 0; j < ms.size; j++)
			logPrint("PROBE miss " + gettime() + " " + ms[j] getEntityNumber() + " " + ms[j].origin + "\n");
		wait 0.05;
	}
}

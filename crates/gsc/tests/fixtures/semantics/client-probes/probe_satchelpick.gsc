//	United Offensive's own slots at a weapon pickup, and how long a swap's
//	drop stays on the ground (docs/research/coduo-diff.md 12.1). Stock dm on
//	UO mp_carentan, one `--probe-uo-weapon direct --probe-team allies
//	--probe-weapon m1carbine_mp` client whose use key the script presses
//	through `iPrintLn("PROBE_IN <buttons> 0 0")`.
//
//	The player is given an mp44 as primary, drops a satchel charge with
//	`dropItem` and, once it has landed and his lockout has run out, stands on
//	it, then presses the use key looking down at it. Then, holding the
//	satchel, a spawned one with his clip full and with it empty; a spawned
//	binocular; a spawned kar98k with both primary slots full, the swap off a
//	placed item; and the mp44 that swap left, the swap off a dropped item.
//	Each swap's drop is followed for 5 s.
//
//	PROBE slots <time> <tag> <primary> <primaryb> <pistol> <grenade> <smokegrenade> <satchel> <binocular> <current> <satchel clip>
//	PROBE drop <time> <entnum> <origin>
//	PROBE trigger <time> <tag> <dropped entnum|none> <dropped origin>
//	PROBE at <time> <tag> <origin>
//	PROBE gone <time> <tag>
//	PROBE kept <time> <tag> <origin>
//	PROBE done <time>

main()
{
	thread run();
	maps\mp\gametypes\dm::main();
}

run()
{
	if (getcvar("mapname") != "mp_carentan")
	{
		logPrint("PROBE unsupported " + getcvar("mapname") + "\n");
		return;
	}
	player = undefined;
	while (!isdefined(player))
	{
		wait 0.05;
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
			if (isdefined(players[i].sessionstate) && players[i].sessionstate == "playing")
				player = players[i];
	}
	wait 2;
	logPrint("PROBE start " + getTime() + "\n");
	player run_player();
	logPrint("PROBE done " + getTime() + "\n");
}

run_player()
{
	flat = (838, 2222, -23);
	//	mp_carentan's placed weapons, which the use key would pick first.
	ents = getentarray();
	for (i = 0; i < ents.size; i++)
		if (isdefined(ents[i].classname) && (ents[i].classname == "mpweapon_panzerfaust" || ents[i].classname == "mpweapon_fg42"))
			ents[i] delete();
	self setorigin(flat);
	self setplayerangles((0, 90, 0));
	self setWeaponSlotWeapon("primary", "mp44_mp");
	self setWeaponSlotClipAmmo("primary", 30);
	self setWeaponSlotAmmo("primary", 120);
	self setSpawnWeapon("mp44_mp");
	self setWeaponSlotWeapon("satchel", "satchelcharge_mp");
	self setWeaponSlotClipAmmo("satchel", 1);
	wait 1;
	self slots("start");

	//	A dropped satchel: the death drop's `dropItem`, off the player.
	item = self dropItem("satchelcharge_mp");
	if (!isdefined(item))
	{
		logPrint("PROBE drop " + getTime() + " undefined\n");
		return;
	}
	logPrint("PROBE drop " + getTime() + " " + item getEntityNumber() + " " + item.origin + "\n");
	self slots("dropped");
	wait 2;
	spot = item.origin;

	self setorigin(spot);
	self setplayerangles((85, 90, 0));
	wait 1;
	self slots("walked");
	self press_use(item, "satchel");
	self slots("satchel");
	wait 5;

	//	Holding the satchel, its clip full: the grab is refused.
	self setorigin(flat);
	self setplayerangles((85, 90, 0));
	wait 0.5;
	s = spawn("mpweapon_satchelcharge", flat + (0, 40, 1));
	wait 1;
	self press_use(s, "full");
	self slots("full");
	wait 0.5;

	//	The same satchel, his clip emptied: ammo only.
	self setWeaponSlotClipAmmo("satchel", 0);
	wait 0.5;
	self press_use(s, "empty");
	self slots("empty");
	wait 0.5;

	b = spawn("mpweapon_binoculars", flat + (0, 40, 1));
	wait 1;
	self press_use(b, "binocular");
	self slots("binocular");
	wait 0.5;

	//	Both primary slots full, a placed kar98k: the swap off a placed item.
	self setWeaponSlotWeapon("primaryb", "m1garand_mp");
	self setWeaponSlotClipAmmo("primaryb", 8);
	self setSpawnWeapon("mp44_mp");
	wait 0.5;
	k = spawn("mpweapon_kar98k", flat + (0, 40, 1));
	wait 1;
	self press_use(k, "kar98k");
	self slots("kar98k");
	wait 5.5;

	//	The kar98k in hand, the mp44 the swap left: the swap off a dropped
	//	item, the playtest's.
	self setSpawnWeapon("kar98k_mp");
	wait 0.5;
	if (!isdefined(level.probe_dropped))
		return;
	self press_use(level.probe_dropped, "mp44");
	self slots("mp44");
	wait 5.5;
}

//	Taps the use key until `item` takes its "trigger" notify or 1 s passes,
//	then follows the drop the notify names.
press_use(item, tag)
{
	level notify("probe_next");
	level.probe_taken = undefined;
	level.probe_dropped = undefined;
	level thread wait_trigger(item, tag);
	self iprintln("PROBE_IN 64 0 0");
	wait 0.2;
	self iprintln("PROBE_IN 0 0 0");
	for (i = 0; i < 16 && !isdefined(level.probe_taken); i++)
		wait 0.05;
	if (!isdefined(level.probe_taken))
	{
		logPrint("PROBE trigger " + getTime() + " " + tag + " refused\n");
		return;
	}
	if (isdefined(level.probe_dropped))
		level thread follow(level.probe_dropped, tag);
}

wait_trigger(item, tag)
{
	level endon("probe_next");
	item endon("death");
	item waittill("trigger", player, dropped);
	level.probe_taken = 1;
	level.probe_dropped = dropped;
	if (isdefined(dropped))
		logPrint("PROBE trigger " + getTime() + " " + tag + " " + dropped getEntityNumber() + " " + dropped.classname + " " + dropped.origin + "\n");
	else
		logPrint("PROBE trigger " + getTime() + " " + tag + " none\n");
}

//	One line per frame the drop moved, until it is freed or 5 s pass.
follow(ent, tag)
{
	o = ent.origin;
	for (i = 0; i < 100; i++)
	{
		wait 0.05;
		if (!isdefined(ent))
		{
			logPrint("PROBE gone " + getTime() + " " + tag + "\n");
			return;
		}
		if (ent.origin != o)
		{
			o = ent.origin;
			logPrint("PROBE at " + getTime() + " " + tag + " " + o + "\n");
		}
	}
	logPrint("PROBE kept " + getTime() + " " + tag + " " + o + "\n");
}

slots(tag)
{
	line = "PROBE slots " + getTime() + " " + tag;
	names = [];
	names[0] = "primary";
	names[1] = "primaryb";
	names[2] = "pistol";
	names[3] = "grenade";
	names[4] = "smokegrenade";
	names[5] = "satchel";
	names[6] = "binocular";
	for (i = 0; i < names.size; i++)
		line = line + " " + self getWeaponSlotWeapon(names[i]);
	line = line + " " + self getcurrentweapon() + " " + self getWeaponSlotClipAmmo("satchel");
	logPrint(line + "\n");
}

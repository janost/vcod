//	Bones of a player playing the animscript's `both` lines, mp_carentan
//	only: probe_torso's placement and tags, every server frame for 24 s
//	while the --save-legs --capture-tag both client throws the frag standing
//	and crouched, runs off a third throw and fires the colt aimed, or a
//	--capture-tag jump client jumps on the run with the frag, the colt and
//	empty hands. No damage lands, so a grenade's blast raises no pain anim:
//
//		PROBE placed <time> <origin>
//		PROBE o <time> <player origin>
//		PROBE b <time> <k> <bone origin> <bone angles>	(k indexes the tags below)
//
//	With +set probe_drop 1, every frame also gives the player the garand,
//	drops it through dropItem (its tag_weapon_right start) and deletes the
//	item, never the held weapon, so the walk's anims stay its own:
//
//		PROBE d <time> <item origin - player origin, each component printed whole>
//
//	Run by tools/run_probe.sh with a --save-legs --capture-tag both or jump
//	client.

main()
{
	thread watch_players();
	maps\mp\gametypes\dm::main();
	level.callbackPlayerDamage = ::no_damage;
}

no_damage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc)
{
}

watch_players()
{
	if (getcvar("mapname") != "mp_carentan")
	{
		logPrint("PROBE unsupported " + getcvar("mapname") + "\n");
		return;
	}
	for (;;)
	{
		players = getentarray("player", "classname");
		for (i = 0; i < players.size; i++)
			players[i] try_run();
		wait 0.05;
	}
}

try_run()
{
	if (!isdefined(self.sessionstate))
		return;
	if (self.sessionstate != "playing")
		return;
	if (isdefined(self.probe_running))
		return;
	if (self.pers["team"] != "allies")
		return;
	self.probe_running = 1;
	self thread phases();
}

phases()
{
	while (getTime() < 25000)
		wait 0.05;
	self setorigin((932, -376, -151.875));
	logPrint("PROBE player " + self getEntityNumber() + " " + self.model + "\n");
	logPrint("PROBE placed " + getTime() + " " + self.origin + "\n");

	tags = [];
	tags[0] = "bip01 pelvis";
	tags[1] = "bip01 spine";
	tags[2] = "bip01 spine2";
	tags[3] = "bip01 neck";
	tags[4] = "bip01 head";
	tags[5] = "bip01 l upperarm";
	tags[6] = "bip01 l forearm";
	tags[7] = "bip01 l hand";
	tags[8] = "bip01 r upperarm";
	tags[9] = "bip01 r forearm";
	tags[10] = "bip01 r hand";
	tags[11] = "tag_weapon_right";
	tags[12] = "bip01 l foot";
	tags[13] = "bip01 r foot";
	marks = [];
	for (j = 0; j < tags.size; j++)
	{
		marks[j] = spawn("script_origin", self.origin);
		marks[j] linkto(self, tags[j], (0, 0, 0), (0, 0, 0));
		logPrint("PROBE tag " + j + " " + tags[j] + " " + marks[j] getEntityNumber() + "\n");
	}

	for (i = 0; i < 480; i++)
	{
		t = getTime();
		logPrint("PROBE o " + t + " " + self.origin + "\n");
		for (j = 0; j < marks.size; j++)
			logPrint("PROBE b " + t + " " + j + " " + marks[j] getorigin() + " " + marks[j].angles + "\n");
		if (getcvar("probe_drop") == "1")
			self drop_garand(t);
		wait 0.05;
	}
	logPrint("PROBE done " + getTime() + "\n");
}

drop_garand(t)
{
	self giveWeapon("m1garand_mp");
	item = self dropItem("m1garand_mp");
	if (!isdefined(item))
	{
		logPrint("PROBE d " + t + " undefined\n");
		return;
	}
	d = item.origin - self.origin;
	logPrint("PROBE d " + t + " " + d[0] + " " + d[1] + " " + d[2] + "\n");
	item delete();
}

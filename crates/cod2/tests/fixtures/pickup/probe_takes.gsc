// The rounds a player takes by touch (cod2-combat.md 6.3): the client stands
// still with an empty grenade and a thompson of no reserve, and each step spawns
// one of the two at its feet.
//   PROBE_GSC=crates/cod2/tests/fixtures/pickup/probe_takes.gsc \
//   tools/run_probe_cod2.sh still mp_toujane -299 997 43 90 <out>
main()
{
	level.callbackStartGameType = ::startGameType;
	level.callbackPlayerConnect = ::playerConnect;
	level.callbackPlayerDisconnect = ::nothing;
	level.callbackPlayerDamage = ::nothing;
	level.callbackPlayerKilled = ::nothing;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

startGameType()
{
	precacheItem("thompson_mp");
	precacheItem("frag_grenade_american_mp");
	game["state"] = "playing";
}

playerConnect()
{
	self waittill("begin");
	self.sessionteam = "none";
	self.sessionstate = "playing";
	self.spectatorclient = -1;
	self.archivetime = 0;
	self.psoffsettime = 0;
	self.statusicon = "";
	self.maxhealth = 100;
	self.health = 100;
	at = (getCvarFloat("probe_x"), getCvarFloat("probe_y"), getCvarFloat("probe_z"));
	self spawn(at, (0, getCvarFloat("probe_yaw"), 0));
	self giveWeapon("thompson_mp");
	self setSpawnWeapon("thompson_mp");
	self setWeaponSlotAmmo("primary", 0);
	self giveWeapon("frag_grenade_american_mp");
	self setWeaponClipAmmo("frag_grenade_american_mp", 0);
	logPrint("PROBE spawned " + self.origin + "\n");
	wait 1;
	self step("weapon_frag_grenade_american_mp");
	self step("weapon_thompson_mp");
	logPrint("PROBE done\n");
}

step(class)
{
	it = spawn(class, self.origin + (0, 0, 1));
	logPrint("PROBE step " + class + " " + isDefined(it) + "\n");
	wait 0.8;
	logPrint("PROBE after " + isDefined(it) + "\n");
	if(isDefined(it))
		it delete();
	wait 0.2;
}

nothing()
{
}

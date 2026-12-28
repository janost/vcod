//	What the weapon builtins do with "none" and with a name no weapon has
//	(cod11-gsc-object-model.md 20). A runtime error ends the server at
//	`developer 1`: `probe_from` starts at the case after it.
//	Run: SECS=40, mp_pavlov +set probe_from 0. 8 s later --probe-secs 20
//	CoD2: tools/run_probe_cod2_gsc.sh with its CLIENT, mp_toujane

main()
{
	level.callbackStartGameType = ::Callback_StartGameType;
	level.callbackPlayerConnect = ::Callback_PlayerConnect;
	level.callbackPlayerDisconnect = ::Callback_PlayerDisconnect;
	level.callbackPlayerDamage = ::Callback_PlayerDamage;
	level.callbackPlayerKilled = ::Callback_PlayerKilled;
	maps\mp\gametypes\_callbacksetup::SetupCallbacks();
}

Callback_StartGameType()
{
	precacheItem("colt_mp");
	precacheItem("m1carbine_mp");
	setarchive(false);
	logPrint("PROBE ready_done\n");
}

Callback_PlayerConnect()
{
	self waittill("begin");
	from = getCvarInt("probe_from");
	for (n = from; n <= 19; n++)
	{
		self fresh();
		logPrint("PROBE case " + n + "\n");
		self one(n);
		self said(n, "now");
		wait 0.5;
		self said(n, "later");
	}
	logPrint("PROBE done\n");
}

fresh()
{
	self.sessionstate = "playing";
	self spawn((0, 0, 512), (0, 0, 0));
	self takeAllWeapons();
	self giveWeapon("colt_mp");
	self giveWeapon("m1carbine_mp");
	self setSpawnWeapon("m1carbine_mp");
	wait 0.2;
}

said(n, when)
{
	logPrint("PROBE state " + n + " " + when + " current=" + self getCurrentWeapon()
		+ " primary=" + self getWeaponSlotWeapon("primary")
		+ " colt=" + self hasWeapon("colt_mp")
		+ " none=" + self hasWeapon("none")
		+ " nosuch=" + self hasWeapon("nosuch_mp") + "\n");
}

one(n)
{
	switch (n)
	{
	case 0:
		break;
	case 1:
		self setSpawnWeapon("none");
		break;
	case 2:
		self setSpawnWeapon("nosuch_mp");
		break;
	case 3:
		self setSpawnWeapon("kar98k_mp");
		break;
	case 4:
		self takeAllWeapons();
		break;
	case 5:
		self takeAllWeapons();
		self setSpawnWeapon("none");
		break;
	case 6:
		self giveMaxAmmo("none");
		break;
	case 7:
		self giveMaxAmmo("nosuch_mp");
		break;
	case 8:
		logPrint("PROBE ret 8 " + self switchToWeapon("none") + "\n");
		break;
	case 9:
		logPrint("PROBE ret 9 " + self switchToWeapon("nosuch_mp") + "\n");
		break;
	case 10:
		self giveStartAmmo("none");
		break;
	case 11:
		self giveStartAmmo("nosuch_mp");
		break;
	case 12:
		self takeWeapon("none");
		break;
	case 13:
		self takeWeapon("nosuch_mp");
		break;
	case 14:
		self setWeaponSlotWeapon("primary", "none");
		break;
	case 15:
		self setWeaponSlotWeapon("primary", "nosuch_mp");
		break;
	case 16:
		self giveWeapon("none");
		break;
	case 17:
		self giveWeapon("nosuch_mp");
		break;
	case 18:
		self spawn((0, 0, 512), (0, 0, 0));
		self giveWeapon("colt_mp");
		self giveWeapon("m1carbine_mp");
		self setSpawnWeapon("none");
		break;
	case 19:
		self spawn((0, 0, 512), (0, 0, 0));
		self giveWeapon("colt_mp");
		self giveWeapon("m1carbine_mp");
		break;
	}
}

Callback_PlayerDisconnect() {}
Callback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {}
Callback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}

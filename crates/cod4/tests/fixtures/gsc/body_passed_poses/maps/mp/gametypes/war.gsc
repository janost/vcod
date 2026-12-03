// vcod's passed-trace body probe for mp_crash, its poses
// (docs/research/cod4-collision.md 3.4.1.7), run by tools/run_probe_cod4_gsc.sh
// with GDB_PY=tools/re/cod4_body_stance_gdb.py: 1.7 has no stance builtin, so
// the gdb script holds the test client's stance button from each `PROBE body
// stance` line on and logs the box the passed traces meet. A test client
// stands, crouches and lies on the ground under the map's middle, dies, and
// dies again leaving a clone; each row traces a line by its box, offsets from
// its origin (the clone's for `corpse_`). A row logs bulletTracePassed and
// sightTracePassed with hitCharacters 1, bulletTrace's fraction, and
// bulletTracePassed with hitCharacters 0, as body_passed's.
main()
{
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::onConnect;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::onKilled;
	level.cloneOnDeath = 0;
	precacheModel( "body_mp_usmc_assault" );
	level thread run();
}

cb() {}

onConnect()
{
	level.bot = self;
}

onKilled( eInflictor, attacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc, psOffsetTime, deathAnimDuration )
{
	if ( level.cloneOnDeath )
		level.body = self clonePlayer( deathAnimDuration );
	self.sessionstate = "dead";
	logPrint( "PROBE body killed " + isDefined( level.body ) + "\n" );
}

vecStr( v )
{
	return v[0] + " " + v[1] + " " + v[2];
}

row( name, s, e )
{
	o = level.base;
	a = o + s;
	b = o + e;
	p = bulletTracePassed( a, b, 1, undefined );
	q = sightTracePassed( a, b, 1, undefined );
	r = bulletTrace( a, b, 1, undefined );
	c = bulletTracePassed( a, b, 0, undefined );
	logPrint( "PROBE body " + name + " " + p + " " + q + " " + r["fraction"] + " " + c + "\n" );
}

stance( name, secs )
{
	logPrint( "PROBE body stance " + name + "\n" );
	wait secs;
	level.base = level.bot.origin;
	logPrint( "PROBE body pose " + name + " " + level.bot getStance() + " " + vecStr( level.base ) + "\n" );
}

spawnBot( at )
{
	level.bot.sessionteam = "allies";
	level.bot.sessionstate = "playing";
	level.bot spawn( at, ( 0, 0, 0 ) );
	level.bot.maxhealth = 100;
	level.bot.health = 100;
}

run()
{
	wait 0.05;
	top = ( 429, 126, 1540 );
	g = bulletTrace( top, top - ( 0, 0, 4000 ), 0, undefined );
	logPrint( "PROBE body ground " + vecStr( g["position"] ) + " " + vecStr( g["normal"] ) + "\n" );
	// A test client too soon after the map load is refused ("reconnect
	// rejected : too soon"): try once a second.
	while ( !isDefined( level.bot ) )
	{
		addTestClient();
		wait 1;
	}
	wait 0.5;
	logPrint( "PROBE body stance stand\n" );
	spawnBot( g["position"] );
	stance( "stand", 1 );
	row( "stand_low_sphere_0.5", ( -150, 0, 10 ), ( -14.625, 0, 10 ) );
	row( "stand_low_sphere_1.5", ( -150, 0, 10 ), ( -15.625, 0, 10 ) );
	row( "stand_low_sphere_2.5", ( -150, 0, 10 ), ( -16.625, 0, 10 ) );
	row( "stand_low_through", ( -150, 0, 10 ), ( 10, 0, 10 ) );
	row( "stand_floor_axis", ( -150, 0, 0.5 ), ( 0, 0, 0.5 ) );
	row( "stand_floor_aside", ( -150, 5, 0.5 ), ( 0, 5, 0.5 ) );
	row( "stand_down_0.5", ( -150, 0, 35 ), ( -15.5, 0, 5 ) );
	row( "stand_down_1.5", ( -150, 0, 35 ), ( -16.5, 0, 5 ) );

	stance( "crouch", 1 );
	row( "crouch_side_0", ( -150, 0, 25 ), ( -15, 0, 25 ) );
	row( "crouch_side_0.5", ( -150, 0, 25 ), ( -15.5, 0, 25 ) );
	row( "crouch_side_1", ( -150, 0, 25 ), ( -16, 0, 25 ) );
	row( "crouch_side_1.5", ( -150, 0, 25 ), ( -16.5, 0, 25 ) );
	row( "crouch_through", ( -150, 0, 25 ), ( 150, 0, 25 ) );
	row( "crouch_aside_14.5", ( -150, 14.5, 25 ), ( 150, 14.5, 25 ) );
	row( "crouch_aside_15.5", ( -150, 15.5, 25 ), ( 150, 15.5, 25 ) );
	row( "crouch_top_0.5", ( 0, 0, 200 ), ( 0, 0, 50.5 ) );
	row( "crouch_top_1.5", ( 0, 0, 200 ), ( 0, 0, 51.5 ) );
	row( "crouch_sphere_0.5", ( -150, 0, 40 ), ( -14.625, 0, 40 ) );
	row( "crouch_sphere_1.5", ( -150, 0, 40 ), ( -15.625, 0, 40 ) );
	row( "crouch_sphere_2.5", ( -150, 0, 40 ), ( -16.625, 0, 40 ) );
	row( "crouch_over_0.5", ( -150, 0, 50.5 ), ( 150, 0, 50.5 ) );
	row( "crouch_stand_band", ( -150, 0, 60 ), ( 150, 0, 60 ) );
	row( "crouch_low_sphere_0.5", ( -150, 0, 10 ), ( -14.625, 0, 10 ) );
	row( "crouch_low_sphere_1.5", ( -150, 0, 10 ), ( -15.625, 0, 10 ) );
	row( "crouch_low_sphere_2.5", ( -150, 0, 10 ), ( -16.625, 0, 10 ) );
	row( "crouch_down_0.5", ( -150, 0, 35 ), ( -15.5, 0, 5 ) );

	stance( "prone", 2 );
	row( "prone_side_0", ( -150, 0, 15 ), ( -15, 0, 15 ) );
	row( "prone_side_0.5", ( -150, 0, 15 ), ( -15.5, 0, 15 ) );
	row( "prone_side_1", ( -150, 0, 15 ), ( -16, 0, 15 ) );
	row( "prone_side_1.5", ( -150, 0, 15 ), ( -16.5, 0, 15 ) );
	row( "prone_through", ( -150, 0, 15 ), ( 150, 0, 15 ) );
	row( "prone_aside_14.5", ( -150, 14.5, 15 ), ( 150, 14.5, 15 ) );
	row( "prone_aside_15.5", ( -150, 15.5, 15 ), ( 150, 15.5, 15 ) );
	row( "prone_top_0.5", ( 0, 0, 200 ), ( 0, 0, 30.5 ) );
	row( "prone_top_1.5", ( 0, 0, 200 ), ( 0, 0, 31.5 ) );
	row( "prone_sphere_0.5", ( -150, 0, 20 ), ( -14.625, 0, 20 ) );
	row( "prone_sphere_1.5", ( -150, 0, 20 ), ( -15.625, 0, 20 ) );
	row( "prone_sphere_2.5", ( -150, 0, 20 ), ( -16.625, 0, 20 ) );
	row( "prone_over_0.5", ( -150, 0, 30.5 ), ( 150, 0, 30.5 ) );
	row( "prone_crouch_band", ( -150, 0, 40 ), ( 150, 0, 40 ) );
	row( "prone_low_sphere_0.5", ( -150, 0, 10 ), ( -14.625, 0, 10 ) );
	row( "prone_low_sphere_1.5", ( -150, 0, 10 ), ( -15.625, 0, 10 ) );
	row( "prone_low_sphere_2.5", ( -150, 0, 10 ), ( -16.625, 0, 10 ) );
	row( "prone_down_0.5", ( -150, 0, 35 ), ( -15.5, 0, 5 ) );

	stance( "stand", 2 );
	// player_die (0x80b1aa0) returns at once for a client with no model.
	level.bot setModel( "body_mp_usmc_assault" );
	wait 0.05;
	level.bot suicide();
	wait 0.5;
	level.base = level.bot.origin;
	logPrint( "PROBE body pose dead " + level.bot.sessionstate + " " + vecStr( level.base ) + "\n" );
	row( "dead_side_0.5", ( -150, 0, 15 ), ( -15.5, 0, 15 ) );
	row( "dead_through", ( -150, 0, 15 ), ( 150, 0, 15 ) );
	row( "dead_through_35", ( -150, 0, 35 ), ( 150, 0, 35 ) );

	spawnBot( g["position"] );
	level.bot setModel( "body_mp_usmc_assault" );
	wait 1;
	level.cloneOnDeath = 1;
	level.bot suicide();
	wait 1;
	level.base = level.body.origin;
	logPrint( "PROBE body pose corpse " + level.bot.origin[2] + " " + vecStr( level.base ) + "\n" );
	row( "corpse_side_0", ( -150, 0, 35 ), ( -15, 0, 35 ) );
	row( "corpse_side_0.5", ( -150, 0, 35 ), ( -15.5, 0, 35 ) );
	row( "corpse_side_1", ( -150, 0, 35 ), ( -16, 0, 35 ) );
	row( "corpse_side_1.5", ( -150, 0, 35 ), ( -16.5, 0, 35 ) );
	row( "corpse_through", ( -150, 0, 35 ), ( 150, 0, 35 ) );
	row( "corpse_aside_15.5", ( -150, 15.5, 35 ), ( 150, 15.5, 35 ) );
	row( "corpse_top_0.5", ( 0, 0, 200 ), ( 0, 0, 70.5 ) );
	row( "corpse_top_1.5", ( 0, 0, 200 ), ( 0, 0, 71.5 ) );
	row( "corpse_low_through", ( -150, 0, 10 ), ( 10, 0, 10 ) );
	logPrint( "PROBE body corpse at " + vecStr( level.body.origin ) + "\n" );
	logPrint( "PROBE body poses done\n" );
}

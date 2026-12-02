// vcod's passed-trace body probe for mp_crash (docs/research/cod4-collision.md
// 3.4.1.7), run by tools/run_probe_cod4_gsc.sh: a test client stands on the
// ground under the map's middle, and each row traces a line by its capsule
// (standing box (-15,-15,0)..(15,15,70): radius 15, sphere centres 15 and 55
// over its origin), offsets from its origin. A row logs bulletTracePassed and
// sightTracePassed with hitCharacters 1, bulletTrace's fraction, and
// bulletTracePassed with hitCharacters 0.
main()
{
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::onConnect;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::cb;
	level thread run();
}

cb() {}

onConnect()
{
	level.bot = self;
}

vecStr( v )
{
	return v[0] + " " + v[1] + " " + v[2];
}

row( name, s, e )
{
	o = level.bot.origin;
	a = o + s;
	b = o + e;
	p = bulletTracePassed( a, b, 1, undefined );
	q = sightTracePassed( a, b, 1, undefined );
	r = bulletTrace( a, b, 1, undefined );
	c = bulletTracePassed( a, b, 0, undefined );
	logPrint( "PROBE body " + name + " " + p + " " + q + " " + r["fraction"] + " " + c + "\n" );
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
	level.bot.sessionteam = "allies";
	level.bot.sessionstate = "playing";
	level.bot spawn( g["position"], ( 0, 0, 0 ) );
	wait 1;
	logPrint( "PROBE body origin " + vecStr( level.bot.origin ) + "\n" );
	row( "side_0", ( -150, 0, 35 ), ( -15, 0, 35 ) );
	row( "side_0.125", ( -150, 0, 35 ), ( -15.125, 0, 35 ) );
	row( "side_0.5", ( -150, 0, 35 ), ( -15.5, 0, 35 ) );
	row( "side_0.875", ( -150, 0, 35 ), ( -15.875, 0, 35 ) );
	row( "side_1", ( -150, 0, 35 ), ( -16, 0, 35 ) );
	row( "side_1.125", ( -150, 0, 35 ), ( -16.125, 0, 35 ) );
	row( "side_1.5", ( -150, 0, 35 ), ( -16.5, 0, 35 ) );
	row( "side_3", ( -150, 0, 35 ), ( -18, 0, 35 ) );
	row( "through", ( -150, 0, 35 ), ( 150, 0, 35 ) );
	row( "aside_14.5", ( -150, 14.5, 35 ), ( 150, 14.5, 35 ) );
	row( "aside_15.5", ( -150, 15.5, 35 ), ( 150, 15.5, 35 ) );
	row( "aside_short", ( -150, 15.5, 35 ), ( -15.5, 15.5, 35 ) );
	row( "away", ( -15.5, 0, 35 ), ( -150, 0, 35 ) );
	row( "diag_0.5", ( -150, -150, 35 ), ( -10.96, -10.96, 35 ) );
	row( "top_0.5", ( 0, 0, 200 ), ( 0, 0, 70.5 ) );
	row( "top_1.5", ( 0, 0, 200 ), ( 0, 0, 71.5 ) );
	row( "sphere_0.5", ( -150, 0, 60 ), ( -14.625, 0, 60 ) );
	row( "sphere_1.5", ( -150, 0, 60 ), ( -15.625, 0, 60 ) );
	row( "sphere_2.5", ( -150, 0, 60 ), ( -16.625, 0, 60 ) );
	row( "over_0.5", ( -150, 0, 70.5 ), ( 150, 0, 70.5 ) );
	row( "over_short", ( -150, 0, 70.5 ), ( -0.5, 0, 70.5 ) );
	logPrint( "PROBE body done\n" );
}

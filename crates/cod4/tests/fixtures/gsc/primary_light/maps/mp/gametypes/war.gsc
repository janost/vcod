// The map's `light` entities that outlive the spawn pass (a `pl#` key,
// cod4-world.md 3.5.2.1): each one's number, origin, angles and targetname,
// then a client's gamestate carries their baselines.
//   DEVELOPER=0 COD4_HOME=<fresh abs path, no +> PROBE_UNTIL='PROBE done' \
//   CLIENT='python3 -I <checkout>/tools/cod4_handshake_probe.py 127.0.0.1:$PORT <out>' \
//   tools/run_probe_cod4_gsc.sh crates/cod4/tests/fixtures/gsc/primary_light/maps/mp/gametypes/war.gsc <map>
main()
{
	level.callbackStartGameType = ::cb;
	level.callbackPlayerConnect = ::cb;
	level.callbackPlayerDisconnect = ::cb;
	level.callbackPlayerDamage = ::cb;
	level.callbackPlayerKilled = ::cb;
	lights = getEntArray( "light", "classname" );
	for ( i = 0; i < lights.size; i++ )
	{
		l = lights[i];
		name = "none";
		if ( isDefined( l.targetname ) )
			name = l.targetname;
		logPrint( "PROBE light " + l getEntityNumber() + " " + l.origin + " " + l.angles + " " + name + "\n" );
	}
	logPrint( "PROBE lights " + lights.size + "\n" );
	level thread done();
}

cb() {}

done()
{
	wait 1;
	logPrint( "PROBE done\n" );
}
